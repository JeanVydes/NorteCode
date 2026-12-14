//! A domain row without ownership must stay inaccessible even to an otherwise
//! valid peer. This uses the same SQLite and listener policy as the daemon.
use super::{
    AttachAccess, AttachRequest, Binding, DiscoverRequest, Endpoint, InvocationId, OTHER, Request,
    Response, Result, ScriptedModel, SessionId, SessionTarget, TOKEN, call, connect, host,
    isolated, storage,
};
use norte_code_core::{directory::SessionDirectory, uploads::UploadIndex};
use norte_code_store_sqlite::SqliteStore;
use std::{net::Ipv4Addr, path::Path, sync::Arc};
use tokio::{net::TcpListener, sync::oneshot};

#[tokio::test]
async fn managed_unowned_root_and_deployment_gate_fail_closed() -> Result<()> {
    isolated(check).await
}

async fn check(base: &Path) -> Result<()> {
    let storage = storage::open(storage::Backend::Sqlite, Some(base)).await?;
    let model = Arc::new(ScriptedModel::new(norte_testing::model("test/scripted")));
    let (runtime, config) = host(
        storage.store.clone(),
        storage.blobs.clone(),
        storage.directory.clone(),
        model.clone(),
    )
    .await?;
    let mut config = Arc::try_unwrap(config).map_err(|_| "unexpected config owner")?;
    config
        .auth_principals
        .insert(OTHER.into(), "second-owner".into());
    let key = runtime
        .service
        .start_session_for("norte-code".into(), Some("No owner".into()))
        .await?;
    let id = SessionId::new(key.as_str())?;
    assert!(storage.uploads.session_owner(key.as_str()).await?.is_none());
    let database = base.join("norte-code/sessions.db");
    assert!(
        SqliteStore::reopen_for_host(&database).await.is_err(),
        "concurrent writer accepted"
    );

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let app = crate::local::managed_router(&listener, &runtime, config, storage).await?;
    let (stop, shutdown) = oneshot::channel();
    let network = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = shutdown.await;
    });
    let inspect = async {
        let answer = exercise(&origin, &id).await;
        let _ = stop.send(());
        answer
    };
    let (served, answer) = tokio::join!(network.into_future(), Box::pin(inspect));
    served?;
    runtime.service.shutdown().await?;
    drop(runtime);
    answer?;
    assert!(model.requests().is_empty());
    let reopened = SqliteStore::reopen_for_host(database).await?;
    reopened.open_session_journal(crate::local::JOURNAL).await?;
    assert!(!reopened.session_journal_requires_reconciliation().await?);
    assert!(reopened.uploads().session_owners().await?.is_empty());
    let sessions = reopened.sessions().await?;
    assert!(matches!(sessions.as_slice(), [row] if row.key == key.as_str() && row.phase.is_idle()));
    Ok(())
}

async fn exercise(origin: &str, id: &SessionId) -> Result<()> {
    let client = reqwest::Client::builder().no_proxy().build()?;
    let info = || client.get(format!("{origin}/raep/v2/info"));
    for denied in [
        info(),
        info().bearer_auth("wrong"),
        info().bearer_auth(TOKEN).header("Origin", "null"),
        info().bearer_auth(TOKEN).header("Host", "localhost"),
        info()
            .bearer_auth(TOKEN)
            .header("Authorization", "Bearer duplicate"),
    ] {
        assert!(denied.send().await?.status().is_client_error());
    }
    assert!(
        info()
            .bearer_auth(TOKEN)
            .send()
            .await?
            .status()
            .is_success()
    );
    for (token, carrier) in [(TOKEN, Binding::HttpSse), (OTHER, Binding::WebSocket)] {
        let mut peer = connect(&Endpoint::new(origin, token)?, carrier).await?;
        let Response::Discovery(discovery) =
            call(&mut peer, Request::Discover(DiscoverRequest {})).await?
        else {
            return Err("authenticated discovery failed".into());
        };
        assert!(matches!(discovery.agents.as_slice(), [agent] if agent.resources.is_empty()));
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
        peer.shutdown().await?;
    }
    Ok(())
}
