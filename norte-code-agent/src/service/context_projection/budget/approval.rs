//! Linear host objects: the serializable ticket is never spend authority.
use super::{E, Phase, PluginId, Route, Uuid};
use crate::{ModelSpec, Service};
use norte::CallId;
use norte_code_wire::{SessionKey, plugin_manifest::PluginCapability};
use std::{
    sync::{Arc, Weak},
    time::Instant,
};

mod source;

struct Binding {
    source: Option<source::Source>,
    service: Weak<Service>,
    key: SessionKey,
    owner: PluginId,
    epoch: Uuid,
    id: CallId,
    revision: u64,
    route_epoch: Uuid,
    route: Route,
    origin: String,
    expires: Instant,
    total: u64,
    output: u64,
}
// Ownership of this one-use receipt is the pending reservation. Moving the
// receipt into confirmation or a worker transfers cleanup; dropping a failed
// bind/queue future must not leave an Offered or Reserved slot blocking retry.
impl Drop for Binding {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl Binding {
    fn service(&self) -> Result<Arc<Service>, E> {
        let service = self.service.upgrade().ok_or(E::Revoked)?;
        if !service.permits_extension_operation(
            &self.key,
            &self.owner,
            PluginCapability::RequestBudgetedSummary,
            self.revision,
        ) {
            return Err(E::Denied);
        }
        Ok(service)
    }
    fn change<T>(&self, f: impl FnOnce(&mut super::Offer) -> Result<T, E>) -> Result<T, E> {
        self.service()?
            .sessions
            .edit(&self.key, |r| {
                let slot = r.live.summary_budget.current(
                    self.id,
                    &self.owner,
                    self.epoch,
                    self.revision,
                )?;
                if slot.route != self.route {
                    return Err(E::Revoked);
                }
                f(slot)
            })
            .ok_or(E::Revoked)?
    }
    fn cancel(&self) {
        if let Some(s) = self.service.upgrade() {
            s.sessions.edit(&self.key, |r| {
                if let Ok(slot) =
                    r.live
                        .summary_budget
                        .current(self.id, &self.owner, self.epoch, self.revision)
                {
                    slot.phase = Phase::Closed;
                }
            });
        }
    }
}

/// Non-cloneable private host handoff; never serialize this object. The
/// controller must see the limits and destination before confirming.
pub struct PreparedSummaryApproval(Binding);
impl PreparedSummaryApproval {
    /// Opaque identity for correlation only.
    #[must_use]
    pub fn id(&self) -> CallId {
        self.0.id
    }
    /// The exact monotonic host deadline, including time already spent awaiting review.
    #[must_use]
    pub fn expires_at(&self) -> Instant {
        self.0.expires
    }
    /// Configured provider identifier.
    #[must_use]
    pub fn provider(&self) -> &str {
        &self.0.route.provider
    }
    /// Configured model identifier.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.0.route.model
    }
    /// Endpoint origin only: never includes URL credentials, query or path.
    #[must_use]
    pub fn origin(&self) -> &str {
        &self.0.origin
    }
    /// Combined native input plus maximum output tokens.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.0.total
    }
    /// Maximum output tokens within the combined bound.
    #[must_use]
    pub fn output(&self) -> u64 {
        self.0.output
    }
    /// One native count and one model stream; neither can be retried.
    #[must_use]
    pub const fn max_operations(&self) -> u8 {
        2
    }
    /// Consume the host-owned approval object after the authenticated actor
    /// revalidates its controller and generation. Does not perform provider I/O.
    /// # Errors
    /// Refuses an expired, cancelled, reconfigured or foreign binding.
    pub fn confirm(self) -> Result<ApprovedSummaryBudget, E> {
        self.0
            .change(|s| s.transition(Phase::Offered, Phase::Reserved))?;
        Ok(ApprovedSummaryBudget(self.0))
    }
    /// Close without dispatch, for dismissal or controller loss.
    pub fn cancel(self) {
        drop(self);
    }
}

/// Linear host authorization. No ticket lookup yields this handle.
pub struct ApprovedSummaryBudget(Binding);
impl ApprovedSummaryBudget {
    /// Burn the first operation, only for the approved route. Caller already
    /// holds the generation permit through count I/O. Never refund an error.
    /// # Errors
    /// Refuses changed route, lost session/grant, expiry or reuse.
    pub fn before_count(&self, spec: &ModelSpec) -> Result<(), E> {
        if Route::from(spec) != self.0.route {
            return Err(E::Revoked);
        }
        self.0
            .change(|s| s.transition(Phase::Reserved, Phase::CountSent))
    }
    /// Burn the second operation against the same sealed request. Caller
    /// holds the generation permit through stream drain.
    /// # Errors
    /// Fails closed for changed route, exceeded ceiling or duplicate generation.
    pub fn before_generation(&self, spec: &ModelSpec, input: u64, output: u64) -> Result<(), E> {
        if Route::from(spec) != self.0.route {
            return Err(E::Revoked);
        }
        self.0.change(|s| s.generate(input, output))
    }
    /// Dispose of the unspent reservation without re-crediting this ticket.
    pub fn cancel(self) {
        drop(self);
    }
}
impl Service {
    /// Create an inert offer for the session's effective route. A profile grant
    /// alone never starts work. Only the host approval channel owns the result.
    /// # Errors
    /// Fails closed if the route, explicit grant or limits are unavailable.
    pub fn offer_summary_approval(
        self: &Arc<Self>,
        key: &SessionKey,
        owner: &PluginId,
        epoch: Uuid,
        total: u64,
        output: u64,
    ) -> Result<PreparedSummaryApproval, E> {
        let config = self.configuration.active();
        let revision = config.revision();
        if !self.permits_extension_operation(
            key,
            owner,
            PluginCapability::RequestBudgetedSummary,
            revision,
        ) {
            return Err(E::Denied);
        }
        let spec = self
            .effective_spec_at(key, &config)
            .map_err(|_| E::Unavailable)?
            .ok_or(E::Unavailable)?;
        let endpoint = url::Url::parse(&spec.endpoint).map_err(|_| E::Invalid)?;
        if !matches!(endpoint.scheme(), "http" | "https") || endpoint.host().is_none() {
            return Err(E::Invalid);
        }
        let origin = endpoint.origin().ascii_serialization();
        let (id, expires, route_epoch) = self
            .sessions
            .edit(key, |r| {
                if r.durable.pending_model.is_some() {
                    return Err(E::Revoked);
                }
                if r.durable.model_selection
                    == norte_code_core::session_stats::ModelSelection::Pinned
                    && r.durable
                        .spec
                        .as_ref()
                        .is_none_or(|v| Route::from(v) != Route::from(&spec))
                {
                    return Err(E::Revoked);
                }
                let id = r.live.summary_budget.offer(
                    owner,
                    epoch,
                    revision,
                    (total, output),
                    Route::from(&spec),
                    Instant::now(),
                )?;
                let expires = r
                    .live
                    .summary_budget
                    .current(id, owner, epoch, revision)?
                    .expires;
                Ok((id, expires, r.live.summary_route_epoch))
            })
            .ok_or(E::Unavailable)??;
        Ok(PreparedSummaryApproval(Binding {
            source: None,
            service: Arc::downgrade(self),
            key: key.clone(),
            owner: owner.clone(),
            epoch,
            id,
            revision,
            route_epoch,
            route: Route::from(&spec),
            origin,
            expires,
            total,
            output,
        }))
    }
}
