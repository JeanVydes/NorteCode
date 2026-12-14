//! Open a preprovisioned, single-owner workspace. Never initialize or repair
//! another deployment on the strength of a network credential.
use super::{
    JOURNAL,
    access::{ExistingSessions, Target, valid_bearer},
    compose, http,
};
use crate::{HostConfig, runtime::AgentRuntime};
use norte_code_agent::{ModelSpec, Service};
use norte_code_config::{Agent, ApiKey};
use norte_code_core::{
    Store,
    catalog::Catalog,
    directory::{EffectLog, SessionDirectory, StoredSession},
    tool_selection::ToolSelection,
    uploads::UploadIndex,
};
use norte_code_store_sqlite::SqliteStore;
use norte_code_wire::SessionKey;
use raep_ports::{DurableSessionJournal, SessionAccess};
use raep_types_v2::{AgentId, Principal, SessionId, SubjectId};
use std::{collections::HashMap, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::net::TcpListener;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Trusted embedding inputs. Run in the dedicated workspace used to provision
/// this database: the agent reads project instructions from the process cwd.
/// No user settings, project overlays or plugin inventory are loaded here.
pub struct LocalConfig {
    /// Literal loopback only. Port zero requests an ephemeral listener.
    pub bind: SocketAddr,
    /// Existing absolute database path on a stable private filesystem.
    pub database: PathBuf,
    /// The only session this instance may serve.
    pub session: SessionId,
    /// Exact, tenant-free name in the existing owner index.
    pub owner: SubjectId,
    /// Dedicated bearer supplied in memory, never a shared fallback.
    pub bearer: ApiKey,
    /// One stationary text profile with a closed tool ceiling and no retries.
    pub profile: Agent,
    /// Trusted native provider and model; no plugin catalogue.
    pub catalog: Arc<Catalog>,
}

pub(super) fn validate(
    bind: SocketAddr,
    owner: &SubjectId,
    p: &Agent,
    catalog: &Catalog,
) -> Result<()> {
    p.validate()?;
    AgentId::new(p.id.as_str())?;
    let owner = owner.as_str();
    let mut tools = ToolSelection::default();
    tools.restrict(&p.tools.enabled, &p.tools.disabled);
    if !bind.ip().is_loopback()
        || owner.trim().is_empty()
        || owner.trim() != owner
        || matches!(owner, "anonymous" | "default")
        || !tools.denies_all()
        || p.compaction.enabled
        || p.retry.max_attempts != 0
        || p.provider_http.connect_max_retries != 0
        || p.skills.enabled
        || !p.plugins.is_empty()
        || !p.delegates.is_empty()
        || !p.mcp_servers.is_empty()
        || !p.extensions.is_empty()
        || p.keys.is_some()
        || catalog.providers().len() != 1
        || catalog.model_count() != 1
    {
        return Err("invalid local host configuration".into());
    }
    Ok(())
}

impl LocalConfig {
    pub(super) fn root(&self, row: &StoredSession) -> bool {
        let Some(stats) = row.stats.as_ref() else {
            return false;
        };
        row.key == self.session.as_str()
            && self.profile.default_provider.as_ref() == Some(&row.provider)
            && self.profile.default_model.as_ref() == Some(&row.model)
            && !row.provider.trim().is_empty()
            && !row.model.trim().is_empty()
            && row.title.is_some()
            && row.phase.is_idle()
            && stats.agent_profile.as_ref() == Some(&self.profile.id)
            && stats.agent_binding.is_none()
            && stats.execution_ceiling.is_none()
            && stats.imported_from.is_none()
            && !stats.imported_suspended
            && stats.parent_client.is_none()
            && stats.depth == 0
            && stats.pending_terminal_turn.is_none()
            && stats.pending_public_id.is_none()
            && stats.pending_model.is_none()
            && stats.pending_reasoning.is_none()
            && stats.pending_steers.is_empty()
            && !stats.delegator_suspended
            && stats.pending_delegator_question_id.is_none()
            && stats.delegator_queue.is_empty()
            && stats.pending_delegator_messages.is_empty()
            && stats.supervised_work.is_empty()
            && stats.extension_state.is_empty()
    }

    async fn route(&self, store: &SqliteStore, uploads: &dyn UploadIndex) -> Result<ModelSpec> {
        let rows = store.sessions().await?;
        let [row] = rows.as_slice() else {
            return Err("expected a single root".into());
        };
        // Service reads project instructions from its canonical cwd. Check the
        // persisted path as text before constructing it; never follow that
        // path. The caller must still trust the workspace and keep it stable.
        let cwd = std::env::current_dir()?.canonicalize()?;
        // StoredSession used Display, so a replacement character may also
        // represent a lossy conversion of a different, non-UTF-8 path.
        let workspace = cwd
            .to_str()
            .filter(|s| !s.contains(char::REPLACEMENT_CHARACTER))
            .ok_or("unrepresentable local workspace")?;
        if row.workdir.as_deref() != Some(workspace) {
            return Err("local workspace mismatch".into());
        }
        let owners = uploads.session_owners().await?;
        if !self.root(row)
            || owners.len() != 1
            || owners.get(&row.key).map(String::as_str) != Some(self.owner.as_str())
            || !store.load(row.norte).await?.phase.is_idle()
            || !store.unfinished_effects().await?.is_empty()
        {
            return Err("not an idle, owned local root".into());
        }
        Ok(ModelSpec::from_catalog(
            &self.profile,
            &self.catalog,
            &row.provider,
            &row.model,
            None,
        )?)
    }
}

/// A bound local server. No raw router or mutable service handle escapes.
pub struct LocalServer {
    listener: TcpListener,
    app: axum::Router,
    service: Arc<Service>,
}

/// Reopen a settled root under exclusive SQLite ownership, then bind.
///
/// # Errors
/// Rejects unsafe configuration, missing or mismatched state, unresolved
/// journal work, unavailable model configuration and bind failures.
pub async fn open(config: LocalConfig) -> Result<LocalServer> {
    if !config.database.is_absolute() || !valid_bearer(config.bearer.expose()) {
        return Err("invalid local host configuration".into());
    }
    validate(config.bind, &config.owner, &config.profile, &config.catalog)?;
    let store = Arc::new(SqliteStore::reopen_for_host(&config.database).await?);
    let readers = super::executions::Readers::default();
    let journal = store
        .open_session_journal_observing_terminals(JOURNAL, readers.observer())
        .await?;
    if store.session_journal_requires_reconciliation().await? {
        return Err("local session requires reconciliation".into());
    }
    let uploads = Arc::new(store.uploads());
    let route = config.route(&store, uploads.as_ref()).await?;
    let service = super::service(config.profile, config.catalog, route, store).await?;
    let result = bind(
        &service,
        uploads,
        (journal, readers),
        config.bind,
        config.session,
        config.owner,
        config.bearer,
    )
    .await;
    if result.is_err() {
        service.shutdown().await?;
    }
    result
}

async fn bind(
    service: &Arc<Service>,
    uploads: Arc<dyn UploadIndex>,
    (journal, readers): (Arc<dyn DurableSessionJournal>, super::executions::Readers),
    bind: SocketAddr,
    session: SessionId,
    owner: SubjectId,
    bearer: ApiKey,
) -> Result<LocalServer> {
    let agent_id = service.config().id;
    let config = Arc::new(HostConfig {
        agent_id: agent_id.clone(),
        auth_principals: HashMap::from([(bearer.expose().to_owned(), owner.as_str().to_owned())]),
        ..HostConfig::default()
    });
    let runtime = AgentRuntime::from_service(service.clone(), agent_id)?;
    let policy = ExistingSessions::new(
        &runtime,
        config,
        uploads,
        Target::Root(session.clone(), owner.clone()),
    )?;
    let principal = Principal {
        subject: owner,
        tenant: None,
    };
    if !policy.exists(&principal, &session).await?
        || service
            .session_spec(&SessionKey::new(session.as_str()))
            .is_none()
    {
        return Err("root unavailable after reopening".into());
    }
    let app = compose(
        &runtime,
        policy,
        Some(journal),
        readers,
        #[cfg(test)]
        None,
    )?;
    let listener = TcpListener::bind(bind).await?;
    let app = http::restrict(app, listener.local_addr()?);
    Ok(LocalServer {
        listener,
        app,
        service: service.clone(),
    })
}

impl LocalServer {
    /// Actual loopback address, including an assigned ephemeral port.
    ///
    /// # Errors
    /// Returns the OS error if the socket can no longer be queried.
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Discard a bound listener before serving, for example if publishing
    /// the private client settings failed. Never poll the HTTP router.
    ///
    /// # Errors
    /// Fails when service shutdown cannot be confirmed.
    pub async fn shutdown(self) -> Result<()> {
        drop(self.listener);
        drop(self.app);
        self.service.shutdown().await?;
        Ok(())
    }

    /// Stop accepting connections, close service admission and drain both.
    /// Await to completion; dropping this future is not graceful shutdown.
    ///
    /// # Errors
    /// Propagates listener failures or an unconfirmed domain or transport drain.
    pub async fn serve_until(self, stop: impl Future<Output = ()>) -> Result<()> {
        let (send, stopped) = tokio::sync::oneshot::channel();
        let server = axum::serve(self.listener, self.app).with_graceful_shutdown(async {
            let _ = stopped.await;
        });
        let server = std::future::IntoFuture::into_future(server);
        tokio::pin!(server);
        let result = tokio::select! {
            result = &mut server => Some(result),
            () = stop => None,
        };
        let _ = send.send(());
        let drained = self.service.shutdown().await;
        if let Some(result) = result {
            result?;
        } else {
            tokio::time::timeout(Duration::from_secs(10), server).await??;
        }
        drained?;
        Ok(())
    }
}
