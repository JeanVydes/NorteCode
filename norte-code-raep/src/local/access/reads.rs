//! Typed session reads. RAEP authorizes an exact live binding before admission.
//! The host checks ownership before reading and again before releasing results.
use super::{
    ExistingSessions, InvocationContext, ResourceRef, RuntimeError, RuntimeFuture, SessionAccess,
    SessionKey,
};
use norte_code_wire::usage::{SESSION_USAGE_OPERATION, SESSION_USAGE_VERSION};
use norte_code_wire::{
    HISTORY_PAGE_OPERATION, HISTORY_PAGE_VERSION, HistoryPage, HistoryPageRequest,
    JOBS_LIST_OPERATION, JOBS_LIST_VERSION, SessionJobs, SessionJobsRequest,
};
use raep_ports::{OperationHandler, OperationSpec};
use raep_server::{OperationError, OperationRegistry};
use raep_types_v2::{
    CapabilitySet, ContractVersion, ExtensionName, Idempotency, InvocationMode, InvocationOutcome,
    OperationContractId, OperationDescriptor, ResourceKind, Scope, SideEffect,
};

mod extension;
mod usage;

pub(super) const MAX_BYTES: usize = 48 * 1024;

pub(super) fn matches_id(
    host: &ExistingSessions,
    id: &OperationContractId,
    session: Option<&raep_types_v2::SessionId>,
) -> bool {
    matches!(
        (id.name.as_str(), id.version.as_str()),
        (HISTORY_PAGE_OPERATION, HISTORY_PAGE_VERSION)
            | (JOBS_LIST_OPERATION, JOBS_LIST_VERSION)
            | (SESSION_USAGE_OPERATION, SESSION_USAGE_VERSION)
    ) || extension::matches(host, id, session)
}

fn descriptor(
    name: &str,
    version: &str,
    title: &str,
    description: &str,
) -> Result<OperationDescriptor, OperationError> {
    let name = ExtensionName::new(name).map_err(|_| OperationError::InvalidSchema)?;
    let version = ContractVersion::new(version).map_err(|_| OperationError::InvalidSchema)?;
    Ok(OperationDescriptor {
        id: OperationContractId {
            name: name.clone(),
            version,
        },
        scope: Scope::Extension(name),
        title: title.into(),
        description: Some(description.into()),
        // Typed registration replaces these slots with generated schemas.
        input_schema: serde_json::Value::Null,
        output_schema: serde_json::Value::Null,
        resources: vec![ResourceKind::Session],
        requires: CapabilitySet::new(),
        side_effect: SideEffect::ReadOnly,
        mode: InvocationMode::Immediate,
        idempotency: Idempotency::Natural,
    })
}

impl ExistingSessions {
    pub(in crate::local) fn operations(&self) -> Result<OperationRegistry, OperationError> {
        let mut registry = OperationRegistry::new(3 + extension::MAX_READS, 16 * 1024, MAX_BYTES);
        if self.managed() {
            extension::register(self, &mut registry)?;
            registry.register(History(self.clone(), descriptor(
                HISTORY_PAGE_OPERATION, HISTORY_PAGE_VERSION,
                "Read active session history",
                "Oldest first, before an exclusive turn cursor. Target 1–100 items; the boundary turn is indivisible. Maximum page 48 KiB.",
            )?))?;
            registry.register(Jobs(self.clone(), descriptor(
                JOBS_LIST_OPERATION, JOBS_LIST_VERSION,
                "Read session job statuses",
                "Request 1–100 retained job IDs and states in ascending ID order. A snapshot only; has_more signals omissions. No output or control.",
            )?))?;
            registry.register(usage::Usage(self.clone(), descriptor(
                SESSION_USAGE_OPERATION, SESSION_USAGE_VERSION,
                "Read session usage",
                "Accounting for this session only. Cost is the priced subtotal, not a complete bill when unpriced_requests is positive. No amount is shown for entirely unpriced usage.",
            )?))?;
        }
        Ok(registry)
    }

    async fn read_key(
        &self,
        ctx: &InvocationContext,
        resource: &ResourceRef,
    ) -> Result<SessionKey, RuntimeError> {
        let ResourceRef::Session(id) = resource else {
            return Err(RuntimeError::NotFound);
        };
        if !self.managed()
            || ctx.key().resource() != resource
            || !self.exists(ctx.principal(), id).await?
        {
            return Err(RuntimeError::NotFound);
        }
        Ok(SessionKey::new(id.as_str()))
    }
}

struct History(ExistingSessions, OperationDescriptor);

impl OperationSpec for History {
    type Input = HistoryPageRequest;
    type Output = HistoryPage;

    fn descriptor(&self) -> OperationDescriptor {
        self.1.clone()
    }
}

impl OperationHandler for History {
    fn invoke<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        resource: &'a ResourceRef,
        request: HistoryPageRequest,
    ) -> RuntimeFuture<'a, InvocationOutcome<HistoryPage>> {
        Box::pin(async move {
            let key = self.0.read_key(ctx, resource).await?;
            let page = self.0.history_page(&key, &request).await?;
            self.0.read_key(ctx, resource).await?;
            Ok(InvocationOutcome::Returned(page))
        })
    }
}

struct Jobs(ExistingSessions, OperationDescriptor);

impl OperationSpec for Jobs {
    type Input = SessionJobsRequest;
    type Output = SessionJobs;

    fn descriptor(&self) -> OperationDescriptor {
        self.1.clone()
    }
}

impl OperationHandler for Jobs {
    fn invoke<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        resource: &'a ResourceRef,
        request: SessionJobsRequest,
    ) -> RuntimeFuture<'a, InvocationOutcome<SessionJobs>> {
        Box::pin(async move {
            if !(1..=100).contains(&request.limit) {
                return Err(RuntimeError::InvalidIdentifier);
            }
            let key = self.0.read_key(ctx, resource).await?;
            // Use the registry's bounded metadata projection, not ListJobs: the
            // latter clones tool output and performs retention maintenance.
            let statuses = self
                .0
                .service
                .session_job_statuses(&key, request.limit)
                .ok_or(RuntimeError::NotFound)?;
            self.0.read_key(ctx, resource).await?;
            Ok(InvocationOutcome::Returned(statuses))
        })
    }
}
