//! Options accepted by the history-only fork before the service creates a session.
use crate::ServiceError;
use norte_code_wire::ForkInclude;

pub(super) fn validate(
    agent: Option<&str>,
    include: Option<ForkInclude>,
) -> Result<(), ServiceError> {
    if agent.is_some() {
        return Err(ServiceError::Unsupported(
            "a fork inherits the source agent; agent_id is not supported",
        ));
    }
    if include.is_some_and(|copy| copy != ForkInclude::default()) {
        return Err(ServiceError::Unsupported(
            "forking uploads, outputs or workspace is not supported",
        ));
    }
    Ok(())
}
