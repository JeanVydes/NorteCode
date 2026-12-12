//! Per-logical-session, ephemeral one-use budget. Neither a profile nor a
//! plugin action can mint credit. Only a host actor may approve a challenge,
//! after displaying the exact bounds. No scratch inference is started here.
use super::{E, PluginId, Uuid};
use norte::CallId;
use std::time::{Duration, Instant};

const LIFETIME: Duration = Duration::from_secs(30);
const MAX_TOTAL: u64 = 65_536;
const MAX_OUTPUT: u64 = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Offered,
    Reserved,
    CountSent,
    GenerationSent,
    Closed,
}

#[derive(Debug)]
struct Offer {
    id: CallId,
    owner: PluginId,
    epoch: Uuid,
    revision: u64,
    route: Route,
    expires: Instant,
    total: u64,
    output: u64,
    phase: Phase,
}

#[derive(Debug, PartialEq, Eq)]
struct Route {
    provider: String,
    model: String,
    endpoint: String,
    schema: norte_code_wire::catalog::WireSchema,
}
impl From<&crate::ModelSpec> for Route {
    fn from(spec: &crate::ModelSpec) -> Self {
        Self {
            provider: spec.provider.clone(),
            model: spec.model.clone(),
            endpoint: spec.endpoint.clone(),
            schema: spec.schema,
        }
    }
}
#[derive(Debug, Default)]
pub(in crate::service) struct SessionBudget(Option<Offer>);

impl SessionBudget {
    fn offer(
        &mut self,
        owner: &PluginId,
        epoch: Uuid,
        revision: u64,
        bounds: (u64, u64),
        route: Route,
        now: Instant,
    ) -> Result<CallId, E> {
        let (total, output) = bounds;
        if total == 0 || total > MAX_TOTAL || output == 0 || output > MAX_OUTPUT || output > total {
            return Err(E::TooLarge);
        }
        if self
            .0
            .as_ref()
            .is_some_and(|s| s.expires > now && s.phase != Phase::Closed)
        {
            return Err(E::Unavailable);
        }
        let id = CallId::new();
        self.0 = Some(Offer {
            id,
            owner: owner.clone(),
            route,
            epoch,
            revision,
            expires: now.checked_add(LIFETIME).ok_or(E::Unavailable)?,
            total,
            output,
            phase: Phase::Offered,
        });
        Ok(id)
    }
    fn current(
        &mut self,
        id: CallId,
        owner: &PluginId,
        epoch: Uuid,
        revision: u64,
    ) -> Result<&mut Offer, E> {
        self.0
            .as_mut()
            .filter(|v| {
                v.id == id
                    && &v.owner == owner
                    && v.epoch == epoch
                    && v.revision == revision
                    && v.expires > Instant::now()
            })
            .ok_or(E::Revoked)
    }
}
impl Offer {
    fn transition(&mut self, expected: Phase, next: Phase) -> Result<(), E> {
        if self.phase != expected {
            return Err(E::Unavailable);
        }
        self.phase = next;
        Ok(())
    }
    fn generate(&mut self, input: u64, output: u64) -> Result<(), E> {
        self.transition(Phase::CountSent, Phase::Closed)?;
        if self.output != output || input.checked_add(output).is_none_or(|n| n > self.total) {
            return Err(E::TooLarge);
        }
        self.phase = Phase::GenerationSent;
        Ok(())
    }
}

mod approval;
pub use approval::{ApprovedSummaryBudget, PreparedSummaryApproval};
#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
