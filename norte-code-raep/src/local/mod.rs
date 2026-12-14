//! Single RAEP 2 composition shared by the managed host and transport tests.
mod access;
mod daemon;
#[cfg(test)]
mod embed;
mod executions;
mod http;
mod projection;

pub(crate) use access::valid_bearer;
#[cfg(test)]
pub(crate) use daemon::managed_router;
pub(crate) use daemon::serve;
#[cfg(test)]
pub(crate) use embed::{LocalConfig, open};

use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::Arc,
};

#[cfg(test)]
use norte_code_agent::{DEFAULT_SYSTEM_PROMPT, ModelSpec, Service, VendorModels};
#[cfg(test)]
use norte_code_config::Agent;
#[cfg(test)]
use norte_code_core::{catalog::Catalog, uploads::UploadIndex};
pub(crate) use norte_code_store_sqlite::SESSION_JOURNAL_POLICY as JOURNAL;
#[cfg(test)]
use norte_code_store_sqlite::SqliteStore;
use raep_server::{ConnectionLimits, ProtocolServer, RuntimeBinding, ServerConfig};
use raep_types_v2::CapabilitySet;

#[cfg(test)]
use crate::HostConfig;
use crate::runtime::AgentRuntime;

#[cfg(test)]
pub(crate) fn loopback_router(
    runtime: &AgentRuntime,
    config: Arc<HostConfig>,
    uploads: Arc<dyn UploadIndex>,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    router(runtime, config, uploads, None, None)
}

pub(crate) const LEASE: std::time::Duration = std::time::Duration::from_secs(5);
#[cfg(test)]
pub(crate) const CUT_LEASE: std::time::Duration = std::time::Duration::from_secs(1);
#[cfg(test)]
pub(crate) type BeforeSubmit = Arc<
    dyn Fn(
            &raep_ports::InvocationContext,
            &raep_types_v2::Message,
        ) -> Result<(), raep_ports::RuntimeError>
        + Send
        + Sync,
>;

#[cfg(test)]
async fn service(
    profile: Agent,
    catalog: Arc<Catalog>,
    route: ModelSpec,
    store: Arc<SqliteStore>,
) -> Result<Arc<Service>, Box<dyn std::error::Error>> {
    Ok(Arc::new(
        Service::with_directory(
            profile,
            catalog,
            Some(route),
            Arc::new(VendorModels),
            store.clone(),
            store.clone(),
            store,
            DEFAULT_SYSTEM_PROMPT,
        )
        .await?,
    ))
}

#[cfg(test)]
pub(crate) fn router(
    runtime: &AgentRuntime,
    config: Arc<HostConfig>,
    uploads: Arc<dyn UploadIndex>,
    journal: Option<Arc<dyn raep_ports::DurableSessionJournal>>,
    cut: Option<BeforeSubmit>,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    let policy = access::ExistingSessions::new(runtime, config, uploads, access::Target::Fixture)?;
    compose(
        runtime,
        policy,
        journal,
        executions::Readers::default(),
        cut,
    )
}

const FRAME_BYTES: u64 = 64 * 1024;

fn compose(
    runtime: &AgentRuntime,
    policy: access::ExistingSessions,
    journal: Option<Arc<dyn raep_ports::DurableSessionJournal>>,
    readers: executions::Readers,
    #[cfg(test)] cut: Option<BeforeSubmit>,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    // The maximum visible text leaves room for worst-case JSON escaping and
    // the bounded envelope. RAEP still enforces its actual encoded frame size.
    const TEXT_BYTES: usize = 8 * 1024;
    let frame_bytes = NonZeroU64::new(policy.config.max_frame_bytes.min(FRAME_BYTES))
        .ok_or("invalid frame limit")?;
    let connections =
        NonZeroUsize::new(policy.config.max_connections).ok_or("invalid connection limit")?;
    let sessions = Arc::new(policy.clone());
    #[cfg(not(test))]
    let lease = LEASE;
    #[cfg(test)]
    let lease = if cut.is_some() { CUT_LEASE } else { LEASE };
    let authorizer = executions::Executions::new(
        runtime.service.clone(),
        policy.clone(),
        TEXT_BYTES,
        readers,
        #[cfg(test)]
        cut.unwrap_or_else(|| Arc::new(|_, _| Ok(()))),
    );
    let executions = Arc::new(authorizer.clone());
    let binding = RuntimeBinding::new(
        sessions.clone(),
        sessions,
        executions.clone(),
        executions.clone(),
        executions.clone(),
        executions,
        policy.operations()?,
    );
    let mut limits = ServerConfig {
        server_version: policy.config.server_version.clone(),
        allowed_capabilities: Some(CapabilitySet::default()),
        connection: ConnectionLimits {
            frame_bytes,
            connections,
            ..ServerConfig::default().connection
        },
        ..ServerConfig::default()
    };
    if journal.is_some() {
        limits.replay.events = JOURNAL.events.try_into()?;
        limits.replay.bytes = JOURNAL.replay_bytes.try_into()?;
        limits.admission.receipts_per_session = JOURNAL.operations.try_into()?;
        limits.admission.executions_per_session = JOURNAL.pending_items.try_into()?;
        limits.admission.receipt_retention = JOURNAL.receipt_retention;
        limits.admission.ownership_lease = lease;
    }
    let mut server = ProtocolServer::with_runtime(limits, binding)?;
    if let Some(journal) = journal {
        server = server.with_durable_journal(journal);
    }
    let shared = raep_http::shared_state(server, authorizer, policy, 8)?;
    Ok(raep_http::router(shared))
}
