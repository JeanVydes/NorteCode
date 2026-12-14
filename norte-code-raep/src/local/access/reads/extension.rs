//! A trusted extension can opt a zero-argument projection into public session output.
//! It receives only its own read-state port. A contract is pinned to one generation;
//! retirement hides it and a new contract snapshot requires daemon recomposition.
use super::{
    ExistingSessions, InvocationContext, InvocationOutcome, OperationContractId,
    OperationDescriptor, OperationError, OperationHandler, OperationRegistry, OperationSpec,
    ResourceRef, RuntimeError, RuntimeFuture, descriptor,
};
use norte_code_agent::service::model_tools::BoundSessionOperations;
use norte_code_plugin_api::{ExtensionError, PluginCapability};
use norte_code_plugin_host::PreparedAction;

pub(super) const MAX_READS: usize = 16;
const VERSION: &str = "1";
const PREFIX: &str = "norte.extension.";

pub(super) fn matches(
    host: &ExistingSessions,
    id: &OperationContractId,
    session: Option<&raep_types_v2::SessionId>,
) -> bool {
    id.version.as_str() == VERSION
        && id.name.as_str().strip_prefix(PREFIX).is_some_and(|name| {
            host.reads.iter().any(|read| {
                read.name().as_str() == name
                    && read.generation().active()
                    && session.is_none_or(|session| {
                        host.service.permits_extension_operation(
                            &super::SessionKey::new(session.as_str()),
                            read.owner(),
                            PluginCapability::ReadState,
                            host.service.configuration_revision(),
                        )
                    })
            })
        })
}

pub(super) fn register(
    host: &ExistingSessions,
    registry: &mut OperationRegistry,
) -> Result<(), OperationError> {
    if host.reads.len() > MAX_READS {
        return Err(OperationError::Capacity);
    }
    for (index, action) in host.reads.iter().enumerate() {
        let name = action.name().as_str();
        let contract = descriptor(
            &format!("{PREFIX}{name}"),
            VERSION,
            name,
            "Read a public extension projection of this session. Requires the owner's ReadState grant.",
        )?;
        registry.register(StateRead(host.clone(), index, contract))?;
    }
    Ok(())
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Query {}
#[derive(serde::Serialize, schemars::JsonSchema)]
struct Reply {
    message: String,
}

struct StateRead(ExistingSessions, usize, OperationDescriptor);

impl OperationSpec for StateRead {
    type Input = Query;
    type Output = Reply;
    fn descriptor(&self) -> OperationDescriptor {
        self.2.clone()
    }
}

impl OperationHandler for StateRead {
    fn invoke<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        resource: &'a ResourceRef,
        _: Query,
    ) -> RuntimeFuture<'a, InvocationOutcome<Reply>> {
        Box::pin(async move {
            let key = self.0.read_key(ctx, resource).await?;
            let action = self.0.reads.get(self.1).ok_or(RuntimeError::NotFound)?;
            let ops = self.bind(action, &key);
            ops.check().map_err(|_| RuntimeError::NotFound)?;
            let message = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                action.public_state_text(&ops),
            )
            .await
            .map_err(|_| RuntimeError::NotFound)?
            .map_err(|_| RuntimeError::NotFound)?;
            if message.len() > 8192 || message.chars().any(char::is_control) {
                return Err(RuntimeError::NotFound);
            }
            self.0.read_key(ctx, resource).await?;
            ops.check().map_err(|_| RuntimeError::NotFound)?;
            Ok(InvocationOutcome::Returned(Reply { message }))
        })
    }
}

impl StateRead {
    fn bind<'a>(
        &'a self,
        action: &'a PreparedAction,
        key: &'a super::SessionKey,
    ) -> BoundSessionOperations<'a> {
        let service = &self.0.service;
        let revision = service.configuration_revision();
        let lease = action.generation();
        let owner = action.owner();
        BoundSessionOperations::new(
            service.clone(),
            key.clone(),
            owner.clone(),
            Box::new(move |required| {
                let read = PluginCapability::ReadState;
                if required.is_some_and(|cap| cap != read) || !action.allows(read) {
                    return Err(ExtensionError::Denied);
                }
                let permit = lease.admit()?;
                if !service.permits_extension_operation(key, owner, read, revision) {
                    return Err(ExtensionError::Denied);
                }
                Ok(Box::new(permit))
            }),
            None,
        )
    }
}
