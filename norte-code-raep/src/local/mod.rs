//! Explicit, single-root HTTP/SSE embedding. No automatic startup or provisioning,
//! plugin loading, controller extensions or recovery of unfinished work.
//! At most 32 windows remain live. Only a confirmed SQLite terminal commit
//! retires a window early; volatile or uncertain windows remain charged.
mod access;
mod embed;
mod executions;
mod http;
pub use embed::{LocalConfig, LocalServer, open};

mod projection;
#[cfg(unix)]
mod provision;
#[cfg(unix)]
pub use provision::{ProvisionConfig, Provisioned, provision};

use std::{num::NonZeroU64, sync::Arc};

use norte_code_agent::{DEFAULT_SYSTEM_PROMPT, ModelSpec, Service, VendorModels};
use norte_code_config::Agent;
use norte_code_core::catalog::Catalog;
#[cfg(test)]
use norte_code_core::uploads::UploadIndex;
use norte_code_store_sqlite::{SessionJournalPolicy, SqliteStore};
use raep_server::{
    ConnectionLimits, OperationRegistry, ProtocolServer, RuntimeBinding, ServerConfig,
};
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

/// Exact SQLite journal policy required of the preprovisioned store.
pub const JOURNAL: SessionJournalPolicy = SessionJournalPolicy {
    value_bytes: 128 * 1024,
    events: 2_000,
    replay_bytes: 8 * 1024 * 1024,
    operations: 128,
    pending_items: 128,
    pending_bytes: 16 * 1024 * 1024,
    receipt_retention: std::time::Duration::from_hours(24),
};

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

fn compose(
    runtime: &AgentRuntime,
    policy: access::ExistingSessions,
    journal: Option<Arc<dyn raep_ports::DurableSessionJournal>>,
    readers: executions::Readers,
    #[cfg(test)] cut: Option<BeforeSubmit>,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    // The maximum visible text leaves room for worst-case JSON escaping and
    // the bounded envelope. RAEP still enforces its actual encoded frame size.
    const FRAME_BYTES: NonZeroU64 = match NonZeroU64::new(64 * 1024) {
        Some(size) => size,
        None => NonZeroU64::MIN,
    };
    const TEXT_BYTES: usize = 8 * 1024;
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
        OperationRegistry::new(1, 4096, 4096),
    );
    let mut limits = ServerConfig {
        allowed_capabilities: Some(CapabilitySet::default()),
        connection: ConnectionLimits {
            frame_bytes: FRAME_BYTES,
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
