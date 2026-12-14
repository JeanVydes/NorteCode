//! Restore with one synthetic SQLite directory shared across workspaces.
//! Never change cwd or environment in the concurrent parent test runner.
use super::super::{SingleModel, closed_profile};
use super::{
    AttachAccess, AttachRequest, Binding, DiscoverRequest, Endpoint, InvocationId, Request,
    Response, Result, ScriptedModel, SessionId, SessionTarget, TOKEN, call, connect, host,
    isolated, storage,
};
use crate::runtime_parts::{PluginCatalogue, RuntimeParts};
use norte_code_core::{catalog::Catalog, directory::StoredSession};
use norte_code_plugin_host::PluginTools;
use norte_code_wire::{Phase, SessionKey};
use raep_types_v2::ResourceRef;
use std::{net::Ipv4Addr, path::Path, sync::Arc};
use tokio::{net::TcpListener, process::Command, sync::oneshot};

#[tokio::test]
async fn managed_workspace_quarantine_precedes_repair() -> Result<()> {
    isolated(async |home| {
        let cwd = home.join("current");
        std::fs::create_dir(&cwd)?;
        let (_, module) = module_path!().split_once("::").ok_or("missing module")?;
        let status = Command::new(std::env::current_exe()?)
            .args(["--ignored", "--exact"])
            .arg(format!("{module}::workspace_child"))
            .current_dir(&cwd)
            .env_clear()
            .env("HOME", home)
            .env("TMPDIR", home)
            .kill_on_drop(true)
            .status()
            .await?;
        assert!(status.success());
        assert!(cwd.join("complete").is_file(), "worker did not finish");
        Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "subprocess of managed_workspace_quarantine_precedes_repair only"]
async fn workspace_child() -> Result<()> {
    let cwd = std::env::current_dir()?.canonicalize()?;
    let home = std::env::temp_dir().canonicalize()?;
    assert_eq!(cwd, home.join("current"));
    assert_eq!(std::env::var_os("HOME").as_deref(), Some(home.as_os_str()));
    assert!(
        home.file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("nc-managed-"))
            .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
    );
    isolated(run).await?;
    std::fs::File::create_new(cwd.join("complete"))?;
    Ok(())
}

async fn run(base: &Path) -> Result<()> {
    let other = base.join("other");
    std::fs::create_dir(&other)?;
    let storage = storage::open(storage::Backend::Sqlite, Some(base)).await?;
    let model = Arc::new(ScriptedModel::new(norte_testing::model("test/scripted")));
    let (seed, config) = host(
        storage.store.clone(),
        storage.blobs.clone(),
        storage.directory.clone(),
        model.clone(),
    )
    .await?;
    for label in ["current", "foreign", "historical"] {
        let key = seed
            .service
            .start_session_for("norte-code".into(), Some(label.into()))
            .await?;
        storage
            .uploads
            .claim_session(key.as_str(), "test-owner")
            .await?;
    }
    seed.service.shutdown().await?;
    drop(seed);
    let mut rows = storage.directory.sessions().await?;
    assert_eq!(rows.len(), 3);
    for row in &mut rows {
        // A stale directory phase would normally trigger repair on startup.
        row.phase = Phase::Running;
        match row.title.as_deref() {
            Some("current") => {}
            Some("foreign") => row.workdir = Some(other.canonicalize()?.display().to_string()),
            Some("historical") => row.workdir = None,
            _ => return Err("unexpected session".into()),
        }
        storage.directory.save_session(row).await?;
    }
    drop(storage);
    let storage = storage::open(storage::Backend::Sqlite, Some(base)).await?;
    let runtime = restore(&storage, &model).await?;
    let current = check_rows(&storage, &rows).await?;
    for row in &rows {
        let key = SessionKey::new(row.key.clone());
        let visible = row.key == current.as_str();
        assert_eq!(
            runtime.service.stored_agent_profile(&key).is_some(),
            visible
        );
        assert_eq!(
            runtime
                .service
                .session_key_for_engine_id(row.norte)
                .is_some(),
            visible
        );
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let endpoint = Endpoint::new(&format!("http://{}", listener.local_addr()?), TOKEN)?;
    let config = Arc::try_unwrap(config).map_err(|_| "shared config")?;
    let app = crate::local::managed_router(&listener, &runtime, config, storage).await?;
    let (stop, shutdown) = oneshot::channel();
    let serve = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = shutdown.await;
    });
    let inspect = async {
        let result = exercise(endpoint, &current, &rows).await;
        let _ = stop.send(());
        result
    };
    let (server, result) = tokio::join!(serve.into_future(), Box::pin(inspect));
    server?;
    result?;
    runtime.service.shutdown().await?;
    drop(runtime);
    assert!(model.requests().is_empty());
    let reopened = storage::open(storage::Backend::Sqlite, Some(base)).await?;
    assert_eq!(check_rows(&reopened, &rows).await?, current);
    duplicate_engine(base, reopened, &model).await
}

async fn check_rows(storage: &storage::Storage, before: &[StoredSession]) -> Result<SessionId> {
    let after = storage.directory.sessions().await?;
    assert_eq!(before.len(), after.len());
    let mut current = None;
    for old in before {
        let found = after.iter().find(|r| r.key == old.key).ok_or("lost row")?;
        assert_eq!(
            storage.uploads.session_owner(&old.key).await?.as_deref(),
            Some("test-owner")
        );
        if old.title.as_deref() == Some("current") {
            assert_eq!(found.phase, Phase::Idle);
            assert_eq!(old.workdir, found.workdir);
            current = Some(SessionId::new(old.key.as_str())?);
        } else {
            assert_eq!(found, old, "unrelated workspace repaired or rewritten");
        }
    }
    current.ok_or_else(|| "missing matching session".into())
}

async fn exercise(endpoint: Endpoint, current: &SessionId, rows: &[StoredSession]) -> Result<()> {
    let mut peer = connect(&endpoint, Binding::HttpSse).await?;
    let Response::Discovery(directory) =
        call(&mut peer, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("missing discovery".into());
    };
    let [agent] = directory.agents.as_slice() else {
        return Err("missing agent".into());
    };
    assert_eq!(agent.resources, vec![ResourceRef::Session(current.clone())]);
    for row in rows.iter().filter(|row| row.key != current.as_str()) {
        let id = SessionId::new(row.key.as_str())?;
        for access in [AttachAccess::Observe, AttachAccess::AcquireController] {
            let attach = AttachRequest {
                target: SessionTarget::Existing(id.clone()),
                access,
                invocation: InvocationId::generate(),
                after: None,
            };
            assert!(matches!(
                call(&mut peer, Request::Attach(attach)).await?,
                Response::Rejected(_)
            ));
        }
    }
    let attach = AttachRequest {
        target: SessionTarget::Existing(current.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: None,
    };
    assert!(matches!(
        call(&mut peer, Request::Attach(attach)).await?,
        Response::Attached(_)
    ));
    peer.shutdown().await?;
    Ok(())
}

async fn restore(
    storage: &storage::Storage,
    model: &Arc<ScriptedModel>,
) -> Result<crate::runtime::AgentRuntime> {
    let profile = closed_profile();
    crate::build_runtime(RuntimeParts {
        workspace: std::env::current_dir()?.canonicalize()?,
        default_agent: profile.clone(),
        profiles: vec![profile],
        tool_policy: norte_code_config::ScopedToolPolicy::default(),
        factory: Arc::new(SingleModel(model.clone())),
        catalog: Arc::new(Catalog::default()),
        store: storage.store.clone(),
        blobs: storage.blobs.clone(),
        directory: storage.directory.clone(),
        plugin_catalogue: &PluginCatalogue::default(),
        plugin_tools: &PluginTools::default(),
        max_queued_inputs: 0,
    })
    .await
}

async fn duplicate_engine(
    base: &Path,
    storage: storage::Storage,
    model: &Arc<ScriptedModel>,
) -> Result<()> {
    // Alias a foreign row to the local engine. A directory-only Running
    // marker would not prove the engine itself escaped read_phase's repair.
    let mut rows = storage.directory.sessions().await?;
    let id = rows
        .iter()
        .find(|r| r.title.as_deref() == Some("current"))
        .ok_or("missing local row")?
        .norte;
    let alias = rows
        .iter_mut()
        .find(|r| r.title.as_deref() == Some("foreign"))
        .ok_or("missing foreign row")?;
    assert_ne!(alias.norte, id);
    alias.norte = id;
    storage.directory.save_session(alias).await?;
    let session = storage.store.load(id).await?;
    storage
        .store
        .commit(norte_code_core::Commit {
            session_id: id,
            expected_version: Some(session.version),
            nodes: Vec::new(),
            head: None,
            phase: Phase::Running,
            turn: session.turn,
            metadata: Some(std::collections::BTreeMap::from([(
                "marker".into(),
                serde_json::json!("untouched"),
            )])),
        })
        .await?;
    drop(storage);
    let storage = storage::open(storage::Backend::Sqlite, Some(base)).await?;
    let before = storage.store.load(id).await?;
    assert_eq!(before.phase, Phase::Running);
    assert_eq!(
        before.metadata.get("marker"),
        Some(&serde_json::json!("untouched"))
    );
    let logical = storage.directory.sessions().await?;
    assert_eq!(logical.iter().filter(|r| r.norte == id).count(), 2);
    let owners = storage.uploads.session_owners().await?;
    let Err(error) = restore(&storage, model).await else {
        return Err("duplicate managed identity accepted".into());
    };
    drop(storage);
    let reopened = storage::open(storage::Backend::Sqlite, Some(base)).await?;
    // Full equality includes the engine version, phase, head and metadata.
    assert_eq!(reopened.store.load(id).await?, before);
    assert_eq!(reopened.directory.sessions().await?, logical);
    assert_eq!(reopened.uploads.session_owners().await?, owners);
    assert!(model.requests().is_empty());
    assert!(
        error
            .to_string()
            .contains("managed directory has duplicate session identities"),
        "{error}"
    );
    Ok(())
}
