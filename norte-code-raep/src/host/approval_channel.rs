//! A private, revocable control channel bound to a confirmed SSE attachment.
//! Client labels are never evidence of authority.
use super::{
    HostError, NorteCodeRaepHost, ServiceFailure, attachment_registry::AttachmentRegistry,
    attachments::AttachmentLifetime,
};
use norte_code_wire::{SessionKey, approval::Invocation};
use raep_types::FrameId;
use std::sync::Arc;
use tokio::sync::broadcast;
use uuid::Uuid;

mod presentation;
mod summary;
use presentation::ActionTickets;
pub(crate) use summary::SummaryOffer;

pub(super) struct ApprovalChannel {
    actions: ActionTickets,
    summary: summary::ChallengeSlot<summary::PendingSummary>,
    frame: FrameId,
    principal: String,
    secret: Uuid,
    // The channel incarnation is the only sender. Its replacement or removal closes all listeners.
    lifetime: tokio::sync::watch::Sender<()>,
    // Owning the subscription makes Ask available only while this controller is connected.
    _watch: broadcast::Receiver<()>,
}

impl AttachmentRegistry {
    pub(super) fn authorize<T>(
        &self,
        session: &str,
        principal: &str,
        secret: Uuid,
        op: impl FnOnce() -> T,
    ) -> Option<T> {
        self.with_channel(session, principal, secret, |_| op())
    }

    /// Wait only for loss of this exact authenticated channel, not a temporarily pending attach.
    /// The receiver neither retains authority nor authorizes a subsequent operation.
    pub(super) fn controller_withdrawn(
        &self,
        session: &str,
        principal: &str,
        secret: Uuid,
    ) -> Option<impl Future<Output = ()> + Send + use<>> {
        let mut signal =
            self.with_channel(session, principal, secret, |ch| ch.lifetime.subscribe())?;
        Some(async move {
            let _ = signal.changed().await;
        })
    }

    fn with_channel<T>(
        &self,
        session: &str,
        principal: &str,
        secret: Uuid,
        op: impl FnOnce(&mut ApprovalChannel) -> T,
    ) -> Option<T> {
        let mut leases = self.leases();
        let entry = leases.get_mut(session)?;
        let controller = entry.active.controller()?;
        let approved = entry.approvals.as_mut()?;
        (entry.pending.is_none()
            && controller.id == approved.frame
            && controller.lifetime == AttachmentLifetime::Stream
            && approved.principal == principal
            && approved.secret == secret)
            .then(|| op(approved))
    }
}
impl NorteCodeRaepHost {
    pub(crate) fn enable_review(
        &self,
        session: &str,
        principal: &str,
        frame: &FrameId,
    ) -> Result<Uuid, HostError> {
        if !self.authentication_enabled() {
            return Err(HostError::Forbidden);
        }
        let service = self.service_for_session(session)?;
        let mut leases = self.leases.leases();
        let entry = leases
            .get_mut(session)
            .filter(|e| e.pending.is_none())
            .ok_or(HostError::Forbidden)?;
        if !entry
            .active
            .controller()
            .is_some_and(|c| &c.id == frame && c.lifetime == AttachmentLifetime::Stream)
        {
            return Err(HostError::Forbidden);
        }
        let secret = Uuid::new_v4();
        let watch = service
            .watch_approvals(&SessionKey::new(session.to_owned()))
            .map_err(|e| HostError::Service(ServiceFailure::caused_by(e)))?;
        entry.approvals = Some(ApprovalChannel {
            actions: ActionTickets::default(),
            summary: summary::ChallengeSlot::default(),
            frame: frame.clone(),
            principal: principal.into(),
            secret,
            lifetime: tokio::sync::watch::channel(()).0,
            _watch: watch,
        });
        Ok(secret)
    }

    /// Sync compare + list/consume; no async gap allows a revoked controller to race admission.
    pub(crate) fn review_approvals(
        &self,
        session: &str,
        principal: &str,
        secret: Uuid,
    ) -> Result<Vec<Invocation>, HostError> {
        let key = SessionKey::new(session.to_owned());
        self.leases
            .authorize(session, principal, secret, || {
                self.service_for_session(session)?
                    .pending_approvals_bounded(&key, 16)
                    .map_err(|e| HostError::Service(ServiceFailure::caused_by(e)))
            })
            .ok_or(HostError::Forbidden)?
            .map(|v| {
                v.into_iter()
                    .map(|p| Invocation {
                        id: p.id.to_string(),
                        turn: p.turn,
                        call: p.call,
                        name: p.name,
                        identity: p.identity,
                        resource_generation: p.resource_generation.map(|id| id.to_string()),
                        arguments: p.arguments,
                        config_revision: p.config_revision,
                    })
                    .collect()
            })
    }
    pub(crate) fn answer_approval(
        &self,
        session: &str,
        principal: &str,
        secret: Uuid,
        id: Uuid,
        allow: bool,
    ) -> Result<(), HostError> {
        let key = SessionKey::new(session.to_owned());
        let registry = Arc::downgrade(&self.leases);
        let scope = session.to_owned();
        let owner = principal.to_owned();
        self.leases
            .authorize(session, principal, secret, || {
                self.service_for_session(session)?
                    .resolve_approval_with_lease(
                        &key,
                        id,
                        allow,
                        principal,
                        Some(Arc::new(move || {
                            registry.upgrade().is_some_and(|r| {
                                r.authorize(&scope, &owner, secret, || ()).is_some()
                            })
                        })),
                    )
                    .map_err(|e| HostError::Service(ServiceFailure::caused_by(e)))
            })
            .ok_or(HostError::Forbidden)?
    }
}
