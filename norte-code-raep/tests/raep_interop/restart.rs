//! Restart after a committed terminal or a prepared submission. No live
//! reader is restored and a startup check does not guard later lease loss.

mod prepared;

use super::{
    TOKEN, adapter, check_directory,
    consumer::{self, Result},
    fixture, host,
};
use chrono::Utc;
use norte_code_core::directory::SessionDirectory;
use norte_code_store_sqlite::SqliteStore;
use norte_testing::ScriptedModel;
use raep_net::Endpoint;
use raep_types_v2::{MessageId, SessionId};
use std::{net::Ipv4Addr, path::Path, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    process::{Child, Command},
    time::{sleep, timeout},
};

const MODE: &str = "NC_RAEP_RESTART_FIXTURE";
const FIRST: &str = "initial";
const SECOND: &str = "reopened";
const DB: &str = "sessions.db";
const LOST: i32 = 74;
const RECONCILE: i32 = 75;

struct Server {
    child: Child,
    session: SessionId,
    port: u16,
    stage: &'static str,
}

impl Server {
    fn spawn(directory: &Path, stage: &'static str) -> Result<Child> {
        let (_, module) = module_path!()
            .split_once("::")
            .ok_or("missing test module")?;
        Ok(Command::new(std::env::current_exe()?)
            .args(["--ignored", "--exact"])
            .arg(format!("{module}::serve_one_instance"))
            .current_dir(directory)
            .env(MODE, stage)
            .kill_on_drop(true)
            .spawn()?)
    }

    async fn start(directory: &Path, stage: &'static str) -> Result<Self> {
        let mut child = Self::spawn(directory, stage)?;
        let ready = directory.join(format!("{stage}.ready"));
        while !ready.try_exists()? {
            if let Some(status) = child.try_wait()? {
                return Err(format!("{stage} exited before listening: {status}").into());
            }
            sleep(Duration::from_millis(15)).await;
        }
        let (session, port) = serde_json::from_slice(&std::fs::read(ready)?)?;
        Ok(Self {
            child,
            session,
            port,
            stage,
        })
    }

    fn endpoint(&self) -> Result<Endpoint> {
        Ok(Endpoint::new(
            &format!("http://127.0.0.1:{}", self.port),
            TOKEN,
        )?)
    }

    async fn stop(&mut self, directory: &Path, message: &MessageId) -> Result<()> {
        let marker = directory.join(format!("{}.stop", self.stage));
        let tmp = marker.with_extension("writing");
        std::fs::write(&tmp, message.as_str())?;
        std::fs::rename(tmp, marker)?;
        let status = self.child.wait().await?;
        if self.stage == FIRST {
            assert_eq!(
                status.code(),
                Some(LOST),
                "first server did not reach the crash point"
            );
        } else {
            assert!(status.success(), "second server failed: {status}");
        }
        Ok(())
    }

    async fn replace(&mut self, directory: &Path, message: MessageId) -> Result<Endpoint> {
        self.stop(directory, &message).await?;
        Self::wait_out_lease(adapter::LEASE).await?;
        let next = Self::start(directory, SECOND).await?;
        assert_eq!(next.session, self.session);
        *self = next;
        self.endpoint()
    }

    async fn wait_out_lease(lease: Duration) -> Result<()> {
        // The old owner is dead, so no renewal can occur after this point.
        // Wait out even a lease renewed just before process loss, on the same
        // wall-clock scale as the journal. The outer deadline bounds clock skew.
        let until = Utc::now()
            .checked_add_signed(chrono::Duration::from_std(lease)?)
            .ok_or("lease deadline overflow")?;
        while let Ok(remaining) = until.signed_duration_since(Utc::now()).to_std() {
            sleep(remaining).await;
        }
        Ok(())
    }
}

#[tokio::test]
async fn websocket_replays_unacknowledged_terminal_after_server_process_loss() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("nc-raep-restart-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir)?;
    timeout(Duration::from_secs(60), async {
        let mut server = Server::start(&dir, FIRST).await?;
        let origin = server.endpoint()?;
        let session = server.session.clone();
        let slot = &mut server;
        let location = dir.as_path();
        let reply = Box::pin(consumer::restart_exchange(
            &origin,
            &session,
            move |message| async move { slot.replace(location, message).await },
        ))
        .await?;
        server.stop(&dir, &reply).await
    })
    .await
    .map_err(|_| "RAEP restart exceeded deadline")??;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// Each subprocess opens an independent SQLite pool, Service and ProtocolServer.
// Readiness publishes only the server's loopback port and session identity.
#[tokio::test]
#[ignore = "subprocess entry point for the WebSocket restart test"]
async fn serve_one_instance() -> Result<()> {
    let Ok(stage) = std::env::var(MODE) else {
        return Ok(());
    };
    assert!(matches!(stage.as_str(), FIRST | SECOND | prepared::STAGE));
    let directory = std::env::current_dir()?;
    let name = directory
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or("invalid fixture directory")?;
    uuid::Uuid::parse_str(
        name.strip_prefix("nc-raep-restart-")
            .ok_or("wrong fixture directory")?,
    )?;
    let initial = stage != SECOND;
    let path = directory.join(DB);
    assert_eq!(path.try_exists()?, !initial);
    let store = Arc::new(SqliteStore::open_for_host(&path).await?);
    let journal = if initial {
        store.initialize_session_journal(adapter::JOURNAL).await?
    } else {
        store.open_session_journal(adapter::JOURNAL).await?
    };
    // An attach, even Observe, can resume a prepared submission. Fail closed
    // before constructing the model, service, router or listener.
    if store.session_journal_requires_reconciliation().await? {
        std::process::exit(RECONCILE);
    }
    let script = ScriptedModel::new(norte_testing::model("test/scripted"));
    let model = Arc::new(if initial {
        script.turn_text(consumer::REPLY)
    } else {
        script
    });
    let (runtime, config) =
        host(store.clone(), store.clone(), store.clone(), model.clone()).await?;
    let uploads = Arc::new(store.uploads());
    let session = if initial {
        fixture::provision(&runtime, &config, uploads.as_ref(), TOKEN).await?
    } else {
        let rows = store.sessions().await?;
        let [row] = rows.as_slice() else {
            return Err("expected original session".into());
        };
        SessionId::new(row.key.as_str())?
    };
    let cut = (stage == prepared::STAGE).then(|| prepared::cut(model.clone(), &directory));
    let router = adapter::router(&runtime, config, uploads, Some(journal), cut)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let ready = directory.join(format!("{stage}.ready"));
    let tmp = ready.with_extension("tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec(&(&session, listener.local_addr()?.port()))?,
    )?;
    std::fs::rename(tmp, ready)?;
    let stop = directory.join(format!("{stage}.stop"));
    let wait = async {
        while !stop.try_exists()? {
            sleep(Duration::from_millis(15)).await;
        }
        Ok::<_, Box<dyn std::error::Error>>(MessageId::new(std::fs::read_to_string(stop)?)?)
    };
    let network = axum::serve(listener, router).into_future();
    tokio::pin!(network);
    let reply = tokio::select! {
        result = &mut network => {
            result?;
            return Err("listener stopped before client barrier".into());
        }
        reply = timeout(Duration::from_secs(45), wait) => reply??,
    };
    if !initial {
        runtime.service.shutdown().await?;
    }
    check_directory(store.as_ref(), &session, &reply).await?;
    assert_eq!(model.request_count(), usize::from(initial));
    if initial {
        // No service shutdown, protocol close, journal release or pool drop.
        std::process::exit(LOST);
    }
    Ok(())
}
