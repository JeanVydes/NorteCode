//! Transient, single-use projection validation in the existing supervised job registry.
use super::{E, PluginId, ProjectionProposal, Service, SessionKey, Uuid, Validated, validate};
use norte::{CallId, Cancellation};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(30);
const PREPARE_BUDGET: Duration = Duration::from_secs(5);

pub(super) enum CandidateWork {
    Projection(ProjectionProposal),
    Summary(Box<super::ApprovedSummaryBudget>),
}

#[derive(Debug)]
pub(in crate::service) struct CandidateSlot {
    ticket: CallId,
    owner: PluginId,
    epoch: Uuid,
    revision: u64,
    expires: Instant,
    cancel: Arc<Cancellation>,
    released: tokio::sync::watch::Receiver<bool>,
    ready: Option<Validated>,
}
impl CandidateSlot {
    fn matches(&self, ticket: CallId, owner: &PluginId, epoch: Uuid, revision: u64) -> bool {
        self.ticket == ticket
            && &self.owner == owner
            && self.epoch == epoch
            && self.revision == revision
    }
}
impl Service {
    /// Reserve one logical-session slot and queue validation. Does not mutate history or a checkpoint.
    /// # Errors
    /// Fails before enqueue on shutdown, session/owner revocation, quota or existing candidate.
    pub fn prepare_context_candidate<G: Send + Sync + 'static>(
        self: &Arc<Self>,
        key: &SessionKey,
        owner: &PluginId,
        epoch: Uuid,
        proposal: ProjectionProposal,
        authority: Arc<dyn Fn() -> Option<G> + Send + Sync>,
    ) -> Result<CallId, E> {
        self.schedule_candidate(
            key,
            owner,
            epoch,
            CandidateWork::Projection(proposal),
            authority,
        )
    }

    pub(super) fn schedule_candidate<G: Send + Sync + 'static>(
        self: &Arc<Self>,
        key: &SessionKey,
        owner: &PluginId,
        epoch: Uuid,
        work: CandidateWork,
        authority: Arc<dyn Fn() -> Option<G> + Send + Sync>,
    ) -> Result<CallId, E> {
        let _permit = authority().ok_or(E::Revoked)?;
        let space = self
            .jobs
            .checkpoint_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| E::TooLarge)?;
        let worker = self.jobs.admit_worker().map_err(|_| E::Unavailable)?;
        let (done, released) = tokio::sync::watch::channel(false);
        let ticket = CallId::new();
        let cancel = Arc::new(Cancellation::new());
        let revision = self.configuration_revision();
        let expires = Instant::now().checked_add(TTL).ok_or(E::Unavailable)?;
        let (label, budget, expiry) = match &work {
            CandidateWork::Projection(_) => ("Prepare context checkpoint", PREPARE_BUDGET, expires),
            CandidateWork::Summary(b) => {
                ("Prepare summary checkpoint", TTL, expires.min(b.deadline()))
            }
        };
        let expires = expiry;
        let job = self
            .sessions
            .edit(key, |s| {
                if s.live.candidate.is_some() {
                    return Err(E::Unavailable);
                }
                let job = self
                    .jobs
                    .try_start(s.id(), ticket, label, cancel.clone())
                    .map_err(|_| E::Unavailable)?;
                s.live.candidate = Some(CandidateSlot {
                    ticket,
                    owner: owner.clone(),
                    epoch,
                    revision,
                    expires,
                    cancel: cancel.clone(),
                    ready: None,
                    released,
                });
                Ok(job)
            })
            .ok_or(E::Unavailable)??;
        let (service, key, owner) = (self.clone(), key.clone(), owner.clone());
        tokio::spawn(async move {
            worker.run(&cancel, async {
                let prepare = async {
                    drop(authority().ok_or(E::Revoked)?);
                    let snap = service.context_snapshot(&key, &owner, epoch).await?;
                    let (proposal,extra) = match work {
                        CandidateWork::Projection(p)=>(p,None),
                        CandidateWork::Summary(b)=>{
                            let authority=b.scoped_authority(authority.clone());
                            let proposal=b.run_summary(&snap,authority.clone()).await?;
                            (proposal,Some(super::LiveProjection::new(authority.clone())))
                        }
                    };
                    let mut checked = validate(proposal, &snap, Some(expires))?;
                    checked.extra=extra;
                    let _admit = authority().ok_or(E::Revoked)?;
                    service.sessions.edit(&key, |s| {
                        let slot = s.live.candidate.as_mut().filter(|v| v.ticket == ticket && !v.cancel.is_cancelled()).ok_or(E::Revoked)?;
                        slot.ready = Some(checked);
                        Ok::<_,E>(())
                    }).ok_or(E::Unavailable)?
                };
                let result = tokio::select! { biased;
                    () = cancel.cancelled() => Err(E::Revoked),
                    r = tokio::time::timeout(budget.min(expires.saturating_duration_since(Instant::now())), prepare) => r.unwrap_or(Err(E::Unavailable)),
                };
                if cancel.is_cancelled() && result.is_err() { service.jobs.cancel(&job); }
                service.jobs.finish(&job, Some(i32::from(result.is_err())));
                if result.is_ok() {
                    tokio::select! { () = cancel.cancelled() => {}, () = tokio::time::sleep_until(expires.into()) => {} }
                }
                service.sessions.edit(&key, |s| {
                    if s.live.candidate.as_ref().is_some_and(|v| v.ticket == ticket) { s.live.candidate = None; }
                });
            }).await;
            drop(space);
            done.send_replace(true);
        });
        Ok(ticket)
    }

    /// Claim an inert candidate, with its original absolute deadline for final writer admission.
    /// # Errors
    /// A missing, retired, expired or cancelled candidate is never usable.
    fn claim_context_candidate(
        &self,
        key: &SessionKey,
        owner: &PluginId,
        epoch: Uuid,
        ticket: CallId,
    ) -> Result<Option<Validated>, E> {
        let revision = self.configuration_revision();
        self.sessions
            .edit(key, |s| {
                let slot = s
                    .live
                    .candidate
                    .as_mut()
                    .filter(|v| v.matches(ticket, owner, epoch, revision))
                    .ok_or(E::Revoked)?;
                if slot.expires <= Instant::now() || slot.cancel.is_cancelled() {
                    return Err(E::Revoked);
                }
                let Some(proposal) = slot.ready.take() else {
                    return Ok(None);
                };
                slot.cancel.cancel();
                s.live.candidate = None;
                Ok(Some(proposal))
            })
            .ok_or(E::Unavailable)?
    }

    /// Apply the already-validated candidate without fetching history again. The source and
    /// live authority still must match at writer admission; no raw proposal can use this path.
    /// # Errors
    /// Rejects unknown/stale/consumed/expired candidates or a lost grant without publishing.
    pub async fn activate_context_candidate<G: Send + Sync + 'static>(
        self: &Arc<Self>,
        key: &SessionKey,
        owner: &PluginId,
        epoch: Uuid,
        ticket: CallId,
        authorize: impl FnOnce() -> Result<G, E> + Send,
        still_current: Arc<dyn Fn() -> Option<G> + Send + Sync>,
    ) -> Result<Option<u64>, E> {
        let Some(checked) = self.claim_context_candidate(key, owner, epoch, ticket)? else {
            return Ok(None);
        };
        self.commit_validated(key, owner, epoch, checked, authorize, still_current)
            .await
            .map(Some)
    }

    /// Cancel one identified, owner-bound preparation or ready candidate.
    /// # Errors
    /// Refuses unknown, foreign and expired generations.
    pub async fn cancel_context_candidate(
        &self,
        key: &SessionKey,
        owner: &PluginId,
        epoch: Uuid,
        ticket: CallId,
    ) -> Result<(), E> {
        let revision = self.configuration_revision();
        let mut released = self
            .sessions
            .edit(key, |s| {
                let slot = s
                    .live
                    .candidate
                    .as_ref()
                    .filter(|v| v.matches(ticket, owner, epoch, revision))
                    .ok_or(E::Revoked)?;
                slot.cancel.cancel();
                Ok::<_, E>(slot.released.clone())
            })
            .ok_or(E::Unavailable)??;
        released
            .wait_for(|v| *v)
            .await
            .map_err(|_| E::Unavailable)?;
        Ok(())
    }
}
