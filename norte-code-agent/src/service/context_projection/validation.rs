use super::{E, LiveProjection, ProjectionProposal, ScopedContextSnapshot};

/// Runtime-private proof of validation against an immutable exact source. Never public or persisted.
#[derive(Debug)]
pub(super) struct Validated {
    pub(super) proposal: ProjectionProposal,
    pub(super) extra: Option<LiveProjection>,
    pub(super) expires: Option<std::time::Instant>,
}
pub(super) fn validate(
    p: ProjectionProposal,
    snapshot: &ScopedContextSnapshot,
    expires: Option<std::time::Instant>,
) -> Result<Validated, E> {
    if p.expected_active != snapshot.active_revision || p.source != snapshot.source {
        return Err(E::Conflict {
            current: snapshot.active_revision,
        });
    }
    if p.edits
        .as_slice()
        .iter()
        .any(|e| !snapshot.editable.values().any(|v| *v == e.target))
    {
        return Err(E::Invalid);
    }
    Ok(Validated {
        proposal: p,
        extra: None,
        expires,
    })
}
