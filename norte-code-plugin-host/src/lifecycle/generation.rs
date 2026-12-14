//! Linearize final effects with activation/retirement; never hold the registry lock across I/O.
use norte_code_plugin_api::ExtensionError;
use std::sync::{
    Arc, Mutex, PoisonError, RwLock, Weak,
    atomic::{AtomicBool, Ordering},
};

pub(crate) struct Permit {
    epoch: uuid::Uuid,
    active: AtomicBool,
    retired: tokio::sync::watch::Sender<bool>,
    transition: Arc<RwLock<()>>,
    in_flight: Mutex<usize>,
}

impl Permit {
    pub(crate) fn new(transition: &Arc<RwLock<()>>) -> Arc<Self> {
        Arc::new(Self {
            transition: transition.clone(),
            active: AtomicBool::new(false),
            in_flight: Mutex::new(0),
            epoch: uuid::Uuid::new_v4(),
            retired: tokio::sync::watch::channel(false).0,
        })
    }
    pub(crate) fn active(&self) -> bool {
        let _guard = self
            .transition
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        self.active.load(Ordering::Acquire)
    }
    pub(crate) fn set(&self, on: bool) {
        self.active.store(on, Ordering::Release);
        if !on {
            self.retired.send_replace(true);
        }
    }
    pub(crate) fn busy(&self) -> bool {
        *self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            != 0
    }
}

/// Opaque reference to one generation, constructed by looking up the registered owner.
/// Not a controller, a reusable grant or a serialized identifier.
#[derive(Clone)]
pub struct GenerationLease(Weak<Permit>);

impl GenerationLease {
    pub(crate) fn new(permit: &Arc<Permit>) -> Self {
        Self(Arc::downgrade(permit))
    }
    /// Compare two host-issued generation identities, not plugin-selected names.
    #[must_use]
    pub fn same_generation(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
    /// Non-authorizing provenance stamp. A replacement process or activation always mints a new one.
    #[must_use]
    pub fn epoch(&self) -> Option<uuid::Uuid> {
        self.0.upgrade().map(|permit| permit.epoch)
    }
    /// Observe retirement or loss of this exact generation without retaining an effect or
    /// keeping its owner alive. This signal grants nothing and cannot cancel the generation.
    pub fn withdrawn(&self) -> impl Future<Output = ()> + Send + use<> {
        let signal = self.0.upgrade().map(|p| p.retired.subscribe());
        async move {
            if let Some(mut signal) = signal {
                let _ = signal.wait_for(|retired| *retired).await;
            }
        }
    }
    /// Whether this generation still serves operations.
    #[must_use]
    pub fn active(&self) -> bool {
        self.0.upgrade().is_some_and(|p| p.active())
    }
    /// Reserve a final effect for its bounded commit. While alive, withdrawal returns busy
    /// without changing the active graph. No lock is held over a store await.
    ///
    /// # Errors
    /// Revoked generations cannot enter; exhausted accounting rejects new effects.
    pub fn admit(&self) -> Result<EffectPermit, ExtensionError> {
        let permit = self.0.upgrade().ok_or(ExtensionError::Revoked)?;
        {
            let _guard = permit
                .transition
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            if !permit.active.load(Ordering::Acquire) {
                return Err(ExtensionError::Revoked);
            }
            let mut count = permit
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *count = count.checked_add(1).ok_or(ExtensionError::TooLarge)?;
        }
        Ok(EffectPermit(permit))
    }
}

/// Holds one admitted final effect, not authority to start any additional operation.
#[must_use]
pub struct EffectPermit(Arc<Permit>);
impl Drop for EffectPermit {
    fn drop(&mut self) {
        let mut count = self
            .0
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *count = count.saturating_sub(1);
    }
}
