//! A service can renew the execution environment between model requests, never
//! between one response and dispatch of that response's tool calls.
use super::Harness;
use norte::{error::Result, model::TurnOptions};
use std::{future::Future, sync::Arc};

type Renew = dyn Fn(u64) -> Result<Option<Harness>> + Send + Sync;
type ReserveOpening = dyn Fn(norte::SessionId) -> Option<Box<dyn Send>> + Send + Sync;

#[derive(Clone)]
pub(super) struct Activation {
    revision: u64,
    options: TurnOptions,
    pub(super) context: Option<super::request_projection::AutomaticProjection>,
    pub(super) guidance: Option<super::request_projection::PromptGuidance>,
    renew: Arc<Renew>,
    opening: Option<Arc<ReserveOpening>>,
}
impl Harness {
    /// The engine-level defaults a turn inherits (FR-ENG-7).
    pub(super) fn default_turn_options(&self) -> TurnOptions {
        TurnOptions {
            params: self.config.params.clone(),
            reasoning: Some(self.config.reasoning),
            tools: None,
            extensions: std::collections::BTreeMap::new(),
        }
    }

    pub(crate) fn with_prompt_override(mut self, content: Option<norte::BlobId>) -> Self {
        self.prompt_override = content;
        self
    }
    pub(crate) async fn project_prompt(&self, history: &mut [norte::Message]) -> Result<()> {
        if let Some(id) = self.prompt_override {
            let first = history
                .first_mut()
                .filter(|m| m.role == norte::Role::System)
                .ok_or_else(|| {
                    norte::Error::InvalidInput("session has no initial system prompt".into())
                })?;
            let bytes = self.blobs.get(id).await?;
            if norte::BlobId::of(&bytes) != id {
                return Err(norte::Error::InvalidInput(
                    "prompt revision content mismatch".into(),
                ));
            }
            *first =
                norte::Message::system(String::from_utf8(bytes).map_err(|_| {
                    norte::Error::InvalidInput("prompt revision must be UTF-8".into())
                })?);
        }
        Ok(())
    }
    pub(crate) fn with_activation(
        mut self,
        revision: u64,
        options: TurnOptions,
        context: Option<super::request_projection::AutomaticProjection>,
        guidance: Option<super::request_projection::PromptGuidance>,
        renew: impl Fn(u64) -> Result<Option<Self>> + Send + Sync + 'static,
    ) -> Self {
        self.activation = Some(Activation {
            revision,
            options,
            context,
            guidance,
            renew: Arc::new(renew),
            opening: None,
        });
        self
    }
    pub(crate) fn with_opening_reservation<G: Send + 'static>(
        mut self,
        reserve: impl Fn(norte::SessionId) -> Option<G> + Send + Sync + 'static,
    ) -> Option<Self> {
        self.activation.as_mut()?.opening = Some(Arc::new(move |session| {
            reserve(session).map(|guard| Box::new(guard) as Box<dyn Send>)
        }));
        Some(self)
    }

    pub(super) async fn open_reserved<T>(
        &self,
        session: norte::SessionId,
        open: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        // Refuse before telemetry. Release on return or cancellation,
        // never while draining the resulting stream.
        let _opening = self.reserve_opening(session)?;
        open.await
    }

    fn reserve_opening(&self, session: norte::SessionId) -> Result<Option<Box<dyn Send>>> {
        self.activation
            .as_ref()
            .and_then(|active| active.opening.as_ref())
            .map(|reserve| {
                reserve(session).ok_or_else(|| {
                    norte::Error::InvalidInput("input no longer available for inference".into())
                })
            })
            .transpose()
    }

    pub(super) fn refresh_for_inference(&mut self) -> Result<()> {
        if let Some(active) = &self.activation
            && let Some(next) = (active.renew)(active.revision)?
        {
            *self = next;
        }
        Ok(())
    }
    pub(super) fn inference_options(&self, explicit: &TurnOptions) -> TurnOptions {
        if let Some(active) = &self.activation {
            return explicit.over(&active.options);
        }
        explicit.over(&self.default_turn_options())
    }
}
