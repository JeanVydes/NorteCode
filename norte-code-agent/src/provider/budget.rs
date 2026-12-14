//! A single route, one native count and one generation. No middleware can change the counted input.
use futures_util::StreamExt as _;
use norte::token_count::TokenCounter;
use norte::{
    GenerationParams, Modality, Model, ModelRequest, ModelStream, ReasoningRequest, Role,
    SupportedParam,
};
use std::sync::Arc;

/// A typed refusal with no prompt, credential, provider body or endpoint embedded.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SummaryRefusal {
    /// This adapter has no native counting port.
    #[error("native input counting unavailable")]
    NoCounter,
    /// The configured adapter could not be constructed.
    #[error("configured adapter unavailable")]
    Unavailable,
    /// A model reference did not match both ports.
    #[error("model mismatch")]
    ModelMismatch,
    /// This narrow path supports only plain single-message text with a known output cap.
    #[error("unsupported summary shape")]
    Shape,
    /// The requested limits or the native count exceed the trusted ceiling.
    #[error("summary budget exceeded")]
    Budget,
    /// Fresh authorization for the requested operation was refused.
    #[error("summary operation denied")]
    Denied,
    /// Native counting was attempted but did not produce an authoritative count.
    #[error("native count failed")]
    Count,
    /// Stream opening failed. No automatic retries follow.
    #[error("generation failed to open")]
    Generation,
}

pub(super) struct Ports {
    pub(super) model: Arc<dyn Model>,
    counter: Option<Arc<dyn TokenCounter>>,
}
impl Ports {
    pub(super) fn with_count_route(mut self, available: bool) -> Self {
        if !available {
            self.counter = None;
        }
        self
    }
    pub(super) fn model_only(m: impl Model + 'static) -> Self {
        Self {
            model: Arc::new(m),
            counter: None,
        }
    }
    pub(super) fn counted(m: impl Model + TokenCounter + 'static) -> Self {
        let both = Arc::new(m);
        Self {
            model: both.clone(),
            counter: Some(both),
        }
    }
}

/// Sealed pair; both halves reference the same configured SDK adapter.
pub struct BudgetedSummaryModel {
    model: Arc<dyn Model>,
    counter: Arc<dyn TokenCounter>,
}
impl TryFrom<Ports> for BudgetedSummaryModel {
    type Error = SummaryRefusal;
    fn try_from(p: Ports) -> Result<Self, Self::Error> {
        Ok(Self {
            model: p.model,
            counter: p.counter.ok_or(SummaryRefusal::NoCounter)?,
        })
    }
}
impl BudgetedSummaryModel {
    /// Seal the final request. The only supported shape is one plain public user text.
    /// # Errors
    /// Refuses unknown/unsupported limits, mismatched models and unsupported request fields.
    pub fn prepare(
        self,
        request: ModelRequest,
        max_input: u64,
        max_output: u64,
    ) -> Result<PreparedSummary, SummaryRefusal> {
        let m = self.model.reference();
        if m != &request.model || self.counter.count_model() != m {
            return Err(SummaryRefusal::ModelMismatch);
        }
        let caps = self.model.capabilities();
        let output = request
            .params
            .max_output_tokens
            .ok_or(SummaryRefusal::Shape)?;
        let window = caps.max_context().ok_or(SummaryRefusal::Shape)?;
        let cap = caps.max_output().ok_or(SummaryRefusal::Shape)?;
        if output == 0 || output > max_output || output > cap || output > window {
            return Err(SummaryRefusal::Budget);
        }
        let default = GenerationParams {
            max_output_tokens: Some(output),
            ..GenerationParams::default()
        };
        if request.params != default
            || request.reasoning != ReasoningRequest::Automatic
            || !request.tools.is_empty()
            || !request.extensions.is_empty()
            || !request.cache_boundaries.is_empty()
            || !caps.modalities().input().contains_key(&Modality::Text)
            || !caps.modalities().output().contains(&Modality::Text)
            || caps.streaming().is_none()
            || !caps
                .generation()
                .supported()
                .contains(&SupportedParam::MaxOutputTokens)
            || caps.check_generation(m, &request.params).is_err()
            || !matches!(request.messages.as_slice(), [msg] if msg.role==Role::User && msg.origin.is_none() && msg.cache.is_critical()
              && matches!(msg.parts.as_slice(), [norte::Part::Text(t)] if !t.text.is_empty() && t.continuity.is_none() && t.citations.is_empty()))
        {
            return Err(SummaryRefusal::Shape);
        }
        Ok(PreparedSummary {
            port: self,
            request,
            max_input: max_input.min(window.saturating_sub(output)),
        })
    }
}
/// A sealed request, not yet counted. It cannot be cloned or sent to the model.
pub struct PreparedSummary {
    port: BudgetedSummaryModel,
    request: ModelRequest,
    max_input: u64,
}
impl PreparedSummary {
    /// Acquire a fresh count permit, then count once through the configured native wire.
    /// # Errors
    /// Refuses denied, failed or over-budget counts; a successful zero is not invented.
    pub async fn count<P: Send>(
        self,
        admit: impl FnOnce() -> Option<P> + Send,
    ) -> Result<CountedSummary, SummaryRefusal> {
        let _permit = admit().ok_or(SummaryRefusal::Denied)?;
        let tokens = self
            .port
            .counter
            .count_input_tokens(&self.request)
            .await
            .map_err(|_| SummaryRefusal::Count)?;
        if tokens > self.max_input {
            return Err(SummaryRefusal::Budget);
        }
        Ok(CountedSummary {
            model: self.port.model,
            request: self.request,
            tokens,
        })
    }
}
/// The exact counted request, consumable only once by the supervisor.
pub struct CountedSummary {
    model: Arc<dyn Model>,
    request: ModelRequest,
    tokens: u64,
}
impl CountedSummary {
    /// Authoritative native count (not billed usage).
    #[must_use]
    pub fn input_tokens(&self) -> u64 {
        self.tokens
    }
    /// Admit one generation at the last boundary. The returned stream owns the permit until dropped.
    /// # Errors
    /// Revocation makes zero generation requests. A failed opening is not retried.
    pub async fn generate<P: Send + 'static>(
        self,
        admit: impl FnOnce() -> Option<P> + Send,
    ) -> Result<ModelStream, SummaryRefusal> {
        let permit = admit().ok_or(SummaryRefusal::Denied)?;
        let stream = self
            .model
            .stream(self.request)
            .await
            .map_err(|_| SummaryRefusal::Generation)?;
        Ok(Box::pin(stream.map(move |event| {
            let _ = &permit;
            event
        })))
    }
}
