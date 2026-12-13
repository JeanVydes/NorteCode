use super::{Arc, E, LiveProjection, ProjectionProposal, ScopedContextSnapshot, Service};
use norte::{Digest, NodeId};
use norte_code_wire::{PluginId, SessionKey, context_projection::ContextRevision};
use uuid::Uuid;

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

pub(super) fn source_revision(
    key: &SessionKey,
    owner: &PluginId,
    epoch: Uuid,
    config: u64,
    graph: norte::SessionId,
    head: NodeId,
    pins: Uuid,
) -> Result<ContextRevision, E> {
    let source = serde_json::to_vec(&(key, owner, epoch, config, graph, head, pins))
        .map_err(|_| E::Invalid)?;
    Ok(ContextRevision(Digest::of(&source)))
}

impl Service {
    pub(super) fn projection_state(
        &self,
        key: &SessionKey,
    ) -> Option<(norte::SessionId, u64, Uuid)> {
        self.sessions.read(key, |r| {
            (
                r.id(),
                r.durable
                    .active_projection
                    .as_ref()
                    .map_or(0, |p| p.revision),
                r.live.pin_epoch,
            )
        })
    }

    /// Captured handles must fail admission after an effective pin change, even after unpin.
    pub(super) fn live_grant<G: Send + Sync + 'static>(
        self: &Arc<Self>,
        key: &SessionKey,
        pins: Uuid,
        still_current: Arc<dyn Fn() -> Option<G> + Send + Sync>,
        extra: Option<LiveProjection>,
    ) -> LiveProjection {
        let check = Arc::downgrade(self);
        let session = key.clone();
        LiveProjection::new(Arc::new(move || {
            let g = still_current()?;
            if check.upgrade()?.pin_epoch(&session)? != pins {
                return None;
            }
            let second = match extra.as_ref() {
                Some(check) => Some(check.admit().ok()?),
                None => None,
            };
            Some((g, second))
        }))
    }
}
