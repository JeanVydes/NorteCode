//! The prepared model may borrow the opening reservation, never extend
//! authorization by retaining a strong reference between build and dispatch.
use crate::runtime::Harness;
use crate::service::{
    Service, compaction_mechanism::CompactionGate, configuration::ConfigReservation,
    construction::SubmittedText,
};
use crate::{ModelFactory, ModelSpec, ServiceError, VendorModels};
use norte_code_wire::SessionKey;
use std::sync::{Arc, OnceLock, Weak};
use tokio_util::sync::CancellationToken;

pub(in crate::service) struct SubmittedOpening {
    live: OnceLock<Weak<ConfigReservation>>,
    cancellation: CancellationToken,
}

impl SubmittedOpening {
    pub(in crate::service) fn new(cancellation: CancellationToken) -> Self {
        Self {
            live: OnceLock::new(),
            cancellation,
        }
    }

    pub(in crate::service) fn authorize(
        &self,
        reservation: ConfigReservation,
    ) -> Option<Arc<ConfigReservation>> {
        let guard = Arc::new(reservation);
        self.live.set(Arc::downgrade(&guard)).ok()?;
        Some(guard)
    }

    fn admit(&self) -> Option<Arc<ConfigReservation>> {
        let guard = self.live.get()?.upgrade()?;
        (!self.cancellation.is_cancelled()).then_some(guard)
    }
}

pub(in crate::service) struct SubmittedRoute<'a> {
    pub(super) revision: u64,
    pub(super) spec: &'a ModelSpec,
    opening: Arc<SubmittedOpening>,
}

impl<'a> SubmittedRoute<'a> {
    pub(in crate::service) fn new(
        (revision, spec): (u64, &'a ModelSpec),
        opening: Arc<SubmittedOpening>,
    ) -> Self {
        Self {
            revision,
            spec,
            opening,
        }
    }

    fn native_model(
        &self,
        factory: &dyn ModelFactory,
        spec: &ModelSpec,
    ) -> Result<Option<Arc<dyn norte::Model>>, ServiceError> {
        // A custom embedding keeps its own factory and logical opening checks.
        // Never bypass an observer or claim control of its underlying transport.
        if factory.type_id() != std::any::TypeId::of::<VendorModels>() {
            return Ok(None);
        }
        let opening = self.opening.clone();
        VendorModels::submitted_model(spec, move || opening.admit()).map(Some)
    }
}

impl Service {
    pub(super) fn build_routed_engine(
        &self,
        spec: &ModelSpec,
        key: &SessionKey,
        gate: Option<Arc<CompactionGate>>,
        submitted: Option<&SubmittedRoute<'_>>,
    ) -> Result<Harness, ServiceError> {
        let text_only = submitted.map(|_| SubmittedText);
        let model = match submitted {
            Some(route) => route.native_model(self.factory.as_ref(), spec)?,
            None => None,
        };
        self.engine_with_model(spec, Some(key), gate, text_only, model)
    }
}
