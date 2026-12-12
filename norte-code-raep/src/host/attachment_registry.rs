//! The live connection authority. Replay metadata can be evicted, but active
//! leases must not disappear when another session connects.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use raep_types::{AttachMode, ClientCapabilities, FrameId};

use super::HostError;
use super::attachments::{Attachment, Attachments};

const MAX_ATTACHED_SESSIONS: usize = 4096;

#[derive(Default)]
pub(super) struct AttachmentRegistry(Mutex<HashMap<String, SessionLeases>>);

#[derive(Default)]
pub(super) struct SessionLeases {
    pub(super) active: Attachments,
    pub(super) pending: Option<FrameId>,
    pub(super) approvals: Option<super::approval_channel::ApprovalChannel>,
}

/// A dropped attach future leaves the previous controller untouched.
pub(super) struct Reservation {
    registry: Arc<AttachmentRegistry>,
    session: String,
    id: FrameId,
}

impl Reservation {
    pub(super) fn grant(self, attachment: Attachment) -> Result<Vec<String>, HostError> {
        let mut sessions = self.registry.leases();
        let current = sessions
            .get_mut(&self.session)
            .filter(|leases| leases.pending.as_ref() == Some(&self.id));
        let leases = current.ok_or(HostError::SessionNotFound)?;
        if attachment.id != self.id {
            return Err(HostError::InvalidFrame(
                "attachment identity changed".to_owned(),
            ));
        }
        leases.pending = None;
        if attachment.mode == AttachMode::Controller {
            leases.approvals = None;
        }
        Ok(leases.active.open(attachment).revoked)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut sessions = self.registry.leases();
        if let Some(leases) = sessions.get_mut(&self.session)
            && leases.pending.as_ref() == Some(&self.id)
        {
            leases.pending = None;
            if leases.active.is_empty() {
                sessions.remove(&self.session);
            }
        }
    }
}

impl AttachmentRegistry {
    pub(super) fn leases(&self) -> MutexGuard<'_, HashMap<String, SessionLeases>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn reserve(
        self: &Arc<Self>,
        session: &str,
        attachment: &Attachment,
        takeover: Option<bool>,
    ) -> Result<Reservation, HostError> {
        let mut sessions = self.leases();
        if !sessions.contains_key(session) && sessions.len() >= MAX_ATTACHED_SESSIONS {
            return Err(HostError::Busy("too many attached sessions".into()));
        }
        let leases = sessions.entry(session.to_owned()).or_default();
        if leases.pending.is_some()
            || (attachment.mode == AttachMode::Controller
                && takeover == Some(false)
                && (leases
                    .active
                    .has_controller_other_than(attachment.client_id.as_deref())
                    || (attachment.lifetime == super::attachments::AttachmentLifetime::Stream
                        && leases.active.controller().is_some_and(|held| {
                            held.lifetime == super::attachments::AttachmentLifetime::Stream
                        }))))
        {
            return Err(HostError::Busy(
                "another attachment holds or is negotiating control".into(),
            ));
        }
        leases.pending = Some(attachment.id.clone());
        Ok(Reservation {
            registry: Arc::clone(self),
            session: session.to_owned(),
            id: attachment.id.clone(),
        })
    }

    pub(super) fn contains(&self, session: &str) -> bool {
        self.leases()
            .get(session)
            .is_some_and(|leases| !leases.active.is_empty())
    }

    /// None means the route must perform its own attachment/admission check.
    pub(super) fn controls(&self, session: &str, client: Option<&str>) -> Option<bool> {
        self.leases().get(session).map(|leases| {
            leases.pending.is_none()
                && leases
                    .active
                    .controller()
                    .is_some_and(|held| held.client_id.as_deref() == client)
        })
    }

    pub(super) fn capabilities(&self, session: &str) -> ClientCapabilities {
        self.leases()
            .get(session)
            .and_then(|leases| leases.active.current())
            .map(|held| held.capabilities.clone())
            .unwrap_or_default()
    }

    pub(super) fn release(&self, session: &str, id: &FrameId) {
        self.close(session, |leases| leases.close(id));
    }

    pub(super) fn detach(&self, session: &str, client: Option<&str>) {
        self.close(session, |leases| {
            if let Some(id) = leases.owned_by(client).map(|held| held.id.clone()) {
                leases.close(&id);
            }
        });
    }

    fn close(&self, session: &str, operation: impl FnOnce(&mut Attachments)) {
        let mut sessions = self.leases();
        if let Some(leases) = sessions.get_mut(session) {
            let previous = leases.active.controller().map(|c| c.id.clone());
            operation(&mut leases.active);
            if leases.active.controller().map(|c| &c.id) != previous.as_ref() {
                leases.approvals = None;
            }
            if leases.active.is_empty() && leases.pending.is_none() {
                sessions.remove(session);
            }
        }
    }
    pub(super) fn remove(&self, session: &str) {
        self.leases().remove(session);
    }
    pub(super) fn clear(&self) {
        self.leases().clear();
    }
}

#[cfg(test)]
#[path = "../../tests/unit/host/attachment_registry.rs"]
mod tests;
