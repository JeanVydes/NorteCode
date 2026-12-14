//! Domain selection, independent of controller transport.
use super::{Failure, FailureKind};
use raep_types_v2::{AgentDescriptor, AgentId, ResourceRef, SessionId};

/// An existing session's profile is an assertion, never a request to switch.
/// Match the exact, principal-visible resource, not the public display name.
pub(super) fn require_agent(
    agents: &[AgentDescriptor],
    session: &SessionId,
    expected: &AgentId,
) -> Result<(), Failure> {
    let target = ResourceRef::Session(session.clone());
    let mut owners = agents.iter().flat_map(|profile| {
        profile
            .resources
            .iter()
            .filter(|resource| **resource == target)
            .map(move |_| &profile.id)
    });
    match (owners.next(), owners.next()) {
        (Some(found), None) if found == expected => Ok(()),
        (Some(_), None) => Err(Failure::new(
            FailureKind::AgentMismatch,
            "session uses another agent; no prompt sent",
        )),
        _ => Err(Failure::new(
            FailureKind::Attach,
            "could not uniquely verify the session agent; no prompt sent",
        )),
    }
}
