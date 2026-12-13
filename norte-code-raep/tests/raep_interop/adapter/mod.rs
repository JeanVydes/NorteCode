//! Loopback composition for the first RAEP 2.0 host witness.
//! A disposable, single-owner text-only runtime is not a production router.
mod access;
mod cancellation;
mod executions;
mod projection;

use std::{num::NonZeroU64, sync::Arc};

use norte_code_core::uploads::UploadIndex;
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
    router(runtime, config, uploads, None)
}

pub(super) const LEASE: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) fn router(
    runtime: &AgentRuntime,
    config: Arc<HostConfig>,
    uploads: Arc<dyn UploadIndex>,
    journal: Option<Arc<dyn raep_ports::DurableSessionJournal>>,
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
    let authorizer =
        executions::Executions::new(runtime.service.clone(), policy.clone(), TEXT_BYTES);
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
        limits.replay.events = std::num::NonZeroUsize::new(4).ok_or("zero replay")?;
        limits.admission.receipts_per_session =
            std::num::NonZeroUsize::new(32).ok_or("zero receipts")?;
        limits.admission.executions_per_session = limits.admission.receipts_per_session;
        limits.admission.ownership_lease = LEASE;
    }
    let mut server = ProtocolServer::with_runtime(limits, binding)?;
    if let Some(journal) = journal {
        server = server.with_durable_journal(journal);
    }
    let shared = raep_http::shared_state(server, authorizer, policy, 8)?;
    Ok(raep_http::router(shared))
}
