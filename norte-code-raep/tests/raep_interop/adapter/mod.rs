//! Loopback composition for the first RAEP 2.0 host witness.
//! A disposable, single-owner text-only runtime is not a production router.
mod access;
mod cancellation;
mod executions;
mod projection;

use std::{num::NonZeroU64, sync::Arc};

use norte_code_core::uploads::UploadIndex;
use norte_code_store_sqlite::SessionJournalPolicy;
use raep_server::{
    ConnectionLimits, OperationRegistry, ProtocolServer, RuntimeBinding, ServerConfig,
};
use raep_types_v2::CapabilitySet;

use crate::{HostConfig, runtime::AgentRuntime};

pub(super) fn loopback_router(
    runtime: &AgentRuntime,
    config: Arc<HostConfig>,
    uploads: Arc<dyn UploadIndex>,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    router(runtime, config, uploads, None, None)
}

pub(super) const LEASE: std::time::Duration = std::time::Duration::from_secs(5);
pub(super) const CUT_LEASE: std::time::Duration = std::time::Duration::from_secs(1);
pub(super) type BeforeSubmit = Arc<
    dyn Fn(
            &raep_ports::InvocationContext,
            &raep_types_v2::Message,
        ) -> Result<(), raep_ports::RuntimeError>
        + Send
        + Sync,
>;

// The restart witness runs with one explicit storage and admission profile.
pub(super) const JOURNAL: SessionJournalPolicy = SessionJournalPolicy {
    value_bytes: 128 * 1024,
    events: 2_000,
    replay_bytes: 8 * 1024 * 1024,
    operations: 128,
    pending_items: 128,
    pending_bytes: 16 * 1024 * 1024,
    receipt_retention: std::time::Duration::from_hours(24),
};

pub(super) fn router(
    runtime: &AgentRuntime,
    config: Arc<HostConfig>,
    uploads: Arc<dyn UploadIndex>,
    journal: Option<Arc<dyn raep_ports::DurableSessionJournal>>,
    cut: Option<BeforeSubmit>,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    // The maximum visible text leaves room for worst-case JSON escaping and
    // the bounded envelope. RAEP still enforces its actual encoded frame size.
    const FRAME_BYTES: NonZeroU64 = match NonZeroU64::new(64 * 1024) {
        Some(size) => size,
        None => NonZeroU64::MIN,
    };
    const TEXT_BYTES: usize = 8 * 1024;
    let policy = access::ExistingSessions::new(runtime, config, uploads)?;
    let sessions = Arc::new(policy.clone());
    let lease = if cut.is_some() { CUT_LEASE } else { LEASE };
    let authorizer = executions::Executions::new(
        runtime.service.clone(),
        policy.clone(),
        TEXT_BYTES,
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
