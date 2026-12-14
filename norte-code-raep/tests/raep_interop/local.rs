//! Native HTTP provider and one preprovisioned root; no service settings.
use super::{
    TOKEN, check_directory,
    consumer::{Binding, REPLY, Result},
    shared_prompt,
};
use crate::local::{JOURNAL, LocalConfig, open};
use norte_code_agent::{DEFAULT_SYSTEM_PROMPT, ModelSpec, Service, VendorModels};
use norte_code_config::ApiKey;
use norte_code_core::{catalog::Catalog, directory::SessionDirectory, uploads::UploadIndex};
use norte_code_store_sqlite::SqliteStore;
use norte_testing::files_server::{Answer, Server};
use raep_net::Endpoint;
use raep_types_v2::{SessionId, SubjectId};
use std::{net::Ipv4Addr, path::Path, sync::Arc, time::Duration};
use tokio::{sync::oneshot, time::timeout};

mod windows;

pub(super) fn provider() -> Server {
    Server::start(vec![provider_answer(REPLY)])
}

pub(super) fn provider_answer(text: &str) -> Answer {
    let delta = serde_json::json!({"choices":[{"index":0,"delta":{"role":"assistant","content":text},"finish_reason":null}]});
    let mut answer = Answer::status("200 OK").with_header("content-type", "text/event-stream");
    answer.body = format!(
        "data: {delta}\n\ndata: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"
    ).into_bytes();
    answer
}

pub(super) fn config(database: &Path, endpoint: &str, session: SessionId) -> Result<LocalConfig> {
    let providers = serde_json::from_value(serde_json::json!({"providers": {
        "test": {"name":"Test","environment_keys":[], "wires":[
            {"api":endpoint, "schema":"openai", "auth":"disabled"}
        ]}
    }}))?;
    let models = serde_json::from_value(serde_json::json!({"models":[
        {"id":"initial","provider_id":"test"}
    ]}))?;
    let mut profile = super::closed_profile();
    profile.default_provider = Some("test".into());
    profile.default_model = Some("initial".into());
    profile.provider_http.connect_max_retries = 0;
    Ok(LocalConfig {
        bind: (Ipv4Addr::LOCALHOST, 0).into(),
        database: database.to_owned(),
        owner: SubjectId::new("test-owner")?,
        session,
        bearer: ApiKey::new(TOKEN),
        profile,
        catalog: Arc::new(Catalog::new(providers, models)?),
    })
}

pub(super) async fn provision(database: &Path, endpoint: &str) -> Result<LocalConfig> {
    let (input, service, store) = unclaimed_root(database, endpoint).await?;
    let uploads = store.uploads();
    let key = input.session.as_str();
    uploads.claim_session(key, input.owner.as_str()).await?;
    assert_eq!(
        uploads.session_owner(key).await?.as_deref(),
        Some(input.owner.as_str())
    );
    service.shutdown().await?;
    Ok(input)
}

// Only the host-generated key is eligible for the first claim. These steps
// are not atomic: a stopped provisioner must leave an unservable root.
async fn unclaimed_root(
    database: &Path,
    endpoint: &str,
) -> Result<(LocalConfig, Service, Arc<SqliteStore>)> {
    let mut input = config(database, endpoint, SessionId::new("unbound")?)?;
    let parent = database.parent().ok_or("missing fixture directory")?;
    if !database.is_absolute() || parent.read_dir()?.next().is_some() {
        return Err("expected a fresh fixture directory".into());
    }
    // Reserve the file exclusively before the migration-capable opener.
    let mut file = std::fs::OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
    drop(file.open(database)?);
    let store = Arc::new(SqliteStore::open_for_host(database).await?);
    store.initialize_session_journal(JOURNAL).await?;
    let spec = ModelSpec::from_catalog(&input.profile, &input.catalog, "test", "initial", None)?;
    let service = Service::with_directory(
        input.profile.clone(),
        input.catalog.clone(),
        Some(spec),
        Arc::new(VendorModels),
        store.clone(),
        store.clone(),
        store.clone(),
        DEFAULT_SYSTEM_PROMPT,
    )
    .await?;
    let profile = &input.profile.id;
    let key = service
        .start_session_for(profile.clone(), Some("Local test".into()))
        .await?;
    assert_eq!(
        service.stored_agent_profile(&key).flatten().as_ref(),
        Some(profile)
    );
    let rows = store.sessions().await?;
    let [row] = rows.as_slice() else {
        return Err("expected one persisted root".into());
    };
    let stats = row.stats.as_ref().ok_or("missing root stats")?;
    assert_eq!(row.key, key.as_str());
    assert_eq!(stats.agent_profile.as_ref(), Some(profile));
    assert!(row.phase.is_idle() && stats.depth == 0 && stats.parent_client.is_none());
    assert_eq!(
        store.uploads().session_owners().await?,
        std::collections::HashMap::new()
    );
    input.session = SessionId::new(key.as_str())?;
    Ok((input, service, store))
}

#[tokio::test]
async fn only_the_provisioned_owner_can_reopen_and_submit_over_local_http() -> Result<()> {
    isolated(exercise, Duration::from_secs(30)).await
}

#[tokio::test]
async fn an_unclaimed_root_is_never_adopted_by_open_or_reprovisioning() -> Result<()> {
    isolated(unclaimed, Duration::from_secs(30)).await
}

async fn isolated(test: impl AsyncFnOnce(&Path) -> Result<()>, limit: Duration) -> Result<()> {
    let root = std::env::temp_dir().join(format!("nc-local-raep-{}", uuid::Uuid::new_v4()));
    let dir = &mut std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(dir, 0o700);
    dir.create(&root)?;
    let result = timeout(limit, Box::pin(test(&root.join("sessions.db")))).await;
    std::fs::remove_dir_all(root)?;
    result?
}

async fn unclaimed(path: &Path) -> Result<()> {
    let model = provider();
    let input = {
        let (input, service, _store) = Box::pin(unclaimed_root(path, &model.base)).await?;
        service.shutdown().await?;
        input
    };
    let session = input.session.clone();
    let refused = open(input).await.err().ok_or("unclaimed root served")?;
    assert_eq!(refused.to_string(), "not an idle, owned local root");
    assert!(Box::pin(provision(path, &model.base)).await.is_err());
    let store = SqliteStore::reopen_for_host(path).await?;
    store.open_session_journal(JOURNAL).await?;
    assert_eq!(
        store.uploads().session_owners().await?,
        std::collections::HashMap::new()
    );
    assert!(matches!(store.sessions().await?.as_slice(), [row] if row.key == session.as_str()));
    assert!(model.recorded().is_empty());
    Ok(())
}

async fn exercise(path: &Path) -> Result<()> {
    let model = provider();
    let missing = config(path, &model.base, SessionId::new("absent")?)?;
    assert!(open(missing).await.is_err());
    assert!(!path.try_exists()?);
    let input = provision(path, &model.base).await?;
    let session = input.session.clone();
    for change in [
        |c: &mut LocalConfig| c.bind.set_ip(Ipv4Addr::UNSPECIFIED.into()),
        |c: &mut LocalConfig| c.owner = SubjectId::new("other").expect("name"),
        |c: &mut LocalConfig| c.owner = SubjectId::new("default").expect("name"),
        |c: &mut LocalConfig| c.session = SessionId::new("different").expect("id"),
        |c: &mut LocalConfig| c.bearer = ApiKey::new(""),
        |c: &mut LocalConfig| c.profile.skills.enabled = true,
        |c: &mut LocalConfig| c.profile.default_model = Some("different".into()),
    ] {
        let mut wrong = config(path, &model.base, session.clone())?;
        change(&mut wrong);
        assert!(open(wrong).await.is_err());
    }
    let server = open(input).await?;
    assert!(
        open(config(path, &model.base, session.clone())?)
            .await
            .is_err()
    );
    let origin = format!("http://{}", server.local_addr()?);
    let (stop, stopped) = oneshot::channel();
    let client = async {
        check_gate(&origin).await?;
        assert!(model.recorded().is_empty());
        let endpoint = Endpoint::new(&origin, TOKEN)?;
        let result = shared_prompt(&endpoint, Binding::HttpSse, &session).await;
        let _ = stop.send(());
        result
    };
    let (network, answer) = tokio::join!(
        server.serve_until(async {
            let _ = stopped.await;
        }),
        client
    );
    network?;
    let reply = answer?;
    let post = model.one();
    assert_eq!((post.method(), post.path()), ("POST", "/chat/completions"));
    assert_eq!(post.header("authorization"), None);
    let store = SqliteStore::reopen_for_host(path).await?;
    store.open_session_journal(JOURNAL).await?;
    assert!(!store.session_journal_requires_reconciliation().await?);
    check_directory(&store, &session, &reply).await
}

pub(super) async fn check_gate(origin: &str) -> Result<()> {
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
        client.get(format!("{origin}/health")).bearer_auth(TOKEN),
        client
            .get(format!("{origin}/raep/v2/ws"))
            .bearer_auth(TOKEN)
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-protocol", raep_http::WEBSOCKET_PROTOCOL)
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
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
    Ok(())
}
