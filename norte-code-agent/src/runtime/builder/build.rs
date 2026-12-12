//! Validate and assemble an immutable engine from the builder's ports.
use super::{Arc, Error, Harness, HarnessBuilder, InterceptorSet, ObserverSet, Result};
impl HarnessBuilder {
    /// Validates the three required ports and returns the engine.
    ///
    /// Everything optional is folded in here: the registry, the policy set and
    /// the layer stack are shared behind an `Arc`, and the observers and
    /// transforms become one [`ObserverSet`] bounded by
    /// [`HarnessConfig::limits`](crate::runtime::HarnessConfig::limits).
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] naming the port that is missing.
    pub fn build(self) -> Result<Harness> {
        let store = self
            .store
            .ok_or_else(|| Error::InvalidInput("engine requires a store".to_owned()))?;
        let blobs = self
            .blobs
            .ok_or_else(|| Error::InvalidInput("engine requires a blob store".to_owned()))?;
        let model = self
            .model
            .ok_or_else(|| Error::InvalidInput("engine requires a model".to_owned()))?;
        let buffer = self.config.event_buffer_capacity;
        Ok(Harness {
            activation: None,
            prompt_override: None,
            projection: None,
            store,
            blobs,
            model,
            tools: Arc::new(self.tools),
            layers: Arc::new(self.layers),
            authorization: self.authorization,
            interceptors: Arc::new(InterceptorSet::new(self.interceptors)),
            observers: Arc::new(ObserverSet::with_transforms(
                self.observers,
                self.transforms,
                buffer,
            )),
            config: Arc::new(self.config),
            media: self.media,
            media_adapter: self.media_adapter,
        })
    }
}
