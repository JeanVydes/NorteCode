//! Local request telemetry.
//!
//! Norte's observers see every engine event but deliberately do not carry the
//! provider's usage payload. The request row therefore comes from a layer that
//! wraps the model stream: it sees the exact request, every stream event
//! (including `Usage`) and the moment the stream ends. An observer records the
//! engine-event counters beside it, which is useful when a provider never
//! reports usage.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Instant;

use crate::runtime::{EngineEvent, Observer, digest_of};
use chrono::{DateTime, Utc};
use futures_core::Stream;
use norte::id::{Digest, VendorExtensionKey, WireFamily};
use norte::{
    Continuation, Layer, LayerContext, ModelRequest, ModelStream, ReasoningRequest, StreamEvent,
    Usage,
};
use norte_code_core::request_record::RequestRecord;
use norte_code_core::request_record::RequestStatus;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::provider::ModelSpec;

const MAX_TELEMETRY_RECORDS: usize = 2_000;

/// The vendor extension that names an upstream provider, when a host pins one.
///
/// Both ids are checked where they are made rather than asserted: a constant
/// that fails validation is a typo in this file, and it answers with nothing
/// rather than ending the process.
static ROUTE_EXTENSION: LazyLock<Option<VendorExtensionKey>> = LazyLock::new(|| {
    WireFamily::new("openai.chat")
        .ok()
        .and_then(|family| VendorExtensionKey::new(family, "provider").ok())
});

/// The metadata a request row carries, beside the provider's own usage.
///
/// It is a struct and not a `json!` object so a key renamed in one place cannot
/// leave a reader looking up the old name: the keys are the field names, and
/// the query layer reads them through [`metadata_key`].
#[derive(serde::Serialize)]
struct RequestMetadataRow {
    wire: String,
    messages: usize,
    tool_declarations: usize,
    cache_boundaries: usize,
    estimated_input_tokens: u64,
    estimated_input_method: String,
    estimated_input_bytes: u64,
    request_digest: String,
    route: RequestRoute,
}

/// Which upstream a request asked for, and which one answered it.
#[derive(serde::Serialize)]
struct RequestRoute {
    requested: Option<Value>,
    served: Value,
}

/// The generation parameters a request carried, with null meaning "not sent".
#[derive(serde::Serialize)]
struct RequestParamsRow {
    temperature: Option<f32>,
    top_p: Option<f32>,
    top_k: Option<u32>,
    min_p: Option<f32>,
    top_a: Option<f32>,
    frequency_penalty: Option<f32>,
    presence_penalty: Option<f32>,
    repetition_penalty: Option<f32>,
    logit_bias: Option<std::collections::BTreeMap<String, f32>>,
    max_output_tokens: Option<u64>,
    stop_sequences: Vec<String>,
    seed: Option<u64>,
    output_schema: bool,
    logprobs: Option<u8>,
}

/// The keys of [`RequestMetadataRow`] the code writes or reads by name.
pub mod metadata_key {
    /// Chunks that carried visible text.
    pub const TEXT_CHUNK_COUNT: &str = "text_chunk_count";
    /// Tokens carried by the streamed deltas.
    pub const DELTA_TOKENS: &str = "delta_tokens";
    /// The retry waits the agent scheduled for a request.
    pub const RETRY_WAITS_MS: &str = "retry_waits_ms";
    /// The retry waits as the clock measured them.
    pub const RETRY_WAITED_MS: &str = "retry_waited_ms";
}

/// Engine-event counters that an observer can update without blocking.
#[derive(Debug, Default)]
pub struct EngineCounters {
    requests: AtomicU64,
    stream_deltas: AtomicU64,
    tool_calls: AtomicU64,
    commits: AtomicU64,
    errors: AtomicU64,
}

/// What the engine counters held at one moment.
#[derive(serde::Serialize)]
struct EngineSnapshot {
    requests: u64,
    stream_deltas: u64,
    tool_calls: u64,
    commits: u64,
    errors: u64,
}

impl EngineCounters {
    /// A snapshot for diagnostics.
    #[must_use]
    pub fn snapshot(&self) -> Value {
        serde_json::to_value(EngineSnapshot {
            requests: self.requests.load(Ordering::Relaxed),
            stream_deltas: self.stream_deltas.load(Ordering::Relaxed),
            tool_calls: self.tool_calls.load(Ordering::Relaxed),
            commits: self.commits.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
        })
        .unwrap_or(Value::Null)
    }

    fn clear(&self) {
        self.requests.store(0, Ordering::Relaxed);
        self.stream_deltas.store(0, Ordering::Relaxed);
        self.tool_calls.store(0, Ordering::Relaxed);
        self.commits.store(0, Ordering::Relaxed);
        self.errors.store(0, Ordering::Relaxed);
    }
}

/// Shared request records and engine counters.
#[derive(Debug, Default)]
pub struct Telemetry {
    records: Mutex<VecDeque<RequestRecord>>,
    counters: EngineCounters,
    /// The waits the agent actually scheduled between retries, per Norte
    /// session, oldest first.
    retry_waits: Mutex<VecDeque<(String, u64)>>,
    /// The same waits as measured by the clock, per Norte session.
    retry_waited: Mutex<VecDeque<(String, u64)>>,
}

impl Telemetry {
    /// Records one request, forgetting the oldest one when the ring is full.
    pub fn push(&self, record: RequestRecord) {
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        if records.len() == MAX_TELEMETRY_RECORDS {
            records.pop_front();
        }
        records.push_back(record);
    }

    /// Clears request samples and aggregate counters.
    pub fn clear(&self) {
        self.records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.retry_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.retry_waited
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.counters.clear();
    }

    /// Remembers the wait scheduled before the next retry of `session`.
    ///
    /// The provider hint and the exponential fallback both end up here, so a
    /// row can show what the agent actually waited, not just what the provider
    /// asked for.
    pub fn record_retry_wait(&self, session: norte::SessionId, delay: Duration) {
        let mut waits = self
            .retry_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if waits.len() == MAX_TELEMETRY_RECORDS {
            waits.pop_front();
        }
        waits.push_back((
            session.to_string(),
            u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
        ));
    }

    /// Remembers how long a scheduled retry wait actually lasted.
    ///
    /// The plan is the intent; this is what the clock measured, so a wait cut
    /// short by a cancellation or stretched by a busy runtime is visible.
    pub fn record_retry_waited(&self, session: norte::SessionId, elapsed: Duration) {
        let mut waits = self
            .retry_waited
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if waits.len() == MAX_TELEMETRY_RECORDS {
            waits.pop_front();
        }
        waits.push_back((
            session.to_string(),
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        ));
    }

    /// Takes the waits measured for `session`, oldest first.
    #[must_use]
    pub fn take_retry_waited(&self, session: norte::SessionId) -> Vec<u64> {
        let mut waits = self
            .retry_waited
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let wanted = session.to_string();
        let (taken, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut *waits)
            .into_iter()
            .partition(|(owner, _)| owner == &wanted);
        *waits = kept.into();
        taken.into_iter().map(|(_, delay)| delay).collect()
    }

    /// Takes the waits recorded for `session`, oldest first.
    #[must_use]
    pub fn take_retry_waits(&self, session: norte::SessionId) -> Vec<u64> {
        let mut waits = self
            .retry_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let wanted = session.to_string();
        let (taken, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut *waits)
            .into_iter()
            .partition(|(owner, _)| owner == &wanted);
        *waits = kept.into();
        taken.into_iter().map(|(_, delay)| delay).collect()
    }

    /// Takes every completed request for a Norte session, oldest first.
    #[must_use]
    pub fn take(&self, norte: norte::SessionId) -> Vec<RequestRecord> {
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        let (taken, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut *records)
            .into_iter()
            .partition(|record| record.norte_session == norte.to_string());
        *records = kept.into();
        taken
    }

    /// The engine-event counters.
    #[must_use]
    pub fn counters(&self) -> &EngineCounters {
        &self.counters
    }

    /// A snapshot of the engine-event counters.
    #[must_use]
    pub fn counter_snapshot(&self) -> Value {
        self.counters.snapshot()
    }
}

/// Watches engine events without blocking the turn.
#[derive(Debug)]
pub struct TelemetryObserver {
    telemetry: Arc<Telemetry>,
}

impl TelemetryObserver {
    /// An observer that updates `telemetry`.
    #[must_use]
    pub fn new(telemetry: Arc<Telemetry>) -> Self {
        Self { telemetry }
    }
}

impl Observer for TelemetryObserver {
    fn name(&self) -> &'static str {
        "telemetry"
    }

    fn observe(&self, event: &EngineEvent) {
        let counters = self.telemetry.counters();
        match event {
            EngineEvent::RequestReconstructed { .. } => {
                counters.requests.fetch_add(1, Ordering::Relaxed);
            }
            EngineEvent::StreamDelta { .. } => {
                counters.stream_deltas.fetch_add(1, Ordering::Relaxed);
            }
            EngineEvent::ToolCallStarted { .. } => {
                counters.tool_calls.fetch_add(1, Ordering::Relaxed);
            }
            EngineEvent::CommitSucceeded { .. } => {
                counters.commits.fetch_add(1, Ordering::Relaxed);
            }
            EngineEvent::Error { .. } => {
                counters.errors.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }
}

/// The layer that turns one model stream into one telemetry row.
#[derive(Debug)]
pub struct TelemetryLayer {
    telemetry: Arc<Telemetry>,
    spec: ModelSpec,
    sandbox: bool,
    sandbox_network: bool,
}

impl TelemetryLayer {
    /// A layer for `spec` that records into `telemetry`.
    #[must_use]
    pub fn new(
        telemetry: Arc<Telemetry>,
        spec: ModelSpec,
        sandbox: bool,
        sandbox_network: bool,
    ) -> Self {
        Self {
            telemetry,
            spec,
            sandbox,
            sandbox_network,
        }
    }
}

#[async_trait::async_trait]
impl Layer for TelemetryLayer {
    fn name(&self) -> &'static str {
        "telemetry"
    }

    async fn wrap(
        &self,
        context: &LayerContext,
        request: ModelRequest,
        next: &dyn Continuation,
    ) -> norte::Result<ModelStream> {
        let started_at = Utc::now();
        let started = Instant::now();
        let metadata = RequestMetadata::from_request(
            &request,
            digest_of(&request),
            &self.spec,
            self.sandbox,
            self.sandbox_network,
        );
        match next.call(context, request).await {
            Ok(stream) => Ok(Box::pin(TelemetryStream {
                inner: stream,
                telemetry: Arc::clone(&self.telemetry),
                spec: self.spec.clone(),
                session: context.session,
                turn: context.turn,
                started,
                started_at,
                first_token: None,
                first_text: None,
                last_token: None,
                last_chunk: None,
                chunk_count: 0,
                delta_tokens: 0,
                text_chunk_count: 0,
                max_chunk_gap: None,
                http_status: None,
                retry_count: None,
                resolved_model: None,
                usage: None,
                finish_reason: None,
                tool_calls: Vec::new(),
                status: None,
                error: None,
                error_kind: None,
                retry_after_ms: None,
                finished: false,
                metadata,
            })),
            Err(error) => {
                let mut record = metadata.record(
                    context.session,
                    context.turn,
                    &self.spec,
                    started_at,
                    started.elapsed(),
                    RequestStatus::Error,
                );
                record.error = Some(error.to_string());
                record.error_kind = error_kind(&error);
                record.retry_after_ms = error
                    .retry_after()
                    .map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX));
                if let norte::Error::Provider(provider) = &error {
                    record.http_status = provider.status;
                    record.retry_count = Some(provider.transport_retries);
                }
                self.telemetry.push(record);
                Err(error)
            }
        }
    }
}

struct RequestMetadata {
    reasoning: Option<String>,
    sandbox: bool,
    sandbox_network: bool,
    params: Value,
    extensions: Value,
    metadata: Value,
}

impl RequestMetadata {
    fn from_request(
        request: &ModelRequest,
        request_digest: Digest,
        spec: &ModelSpec,
        sandbox: bool,
        sandbox_network: bool,
    ) -> Self {
        let bytes =
            serde_json::to_vec(&(&request.messages, &request.tools)).map_or(0, |bytes| bytes.len());
        Self {
            reasoning: Some(reasoning_label(request.reasoning)),
            sandbox,
            sandbox_network,
            params: params_value(&request.params),
            extensions: serde_json::to_value(&request.extensions).unwrap_or(Value::Null),
            metadata: serde_json::to_value(RequestMetadataRow {
                wire: format!("{:?}", spec.schema),
                // Keep the estimate's basis visible without storing message content.
                messages: request.messages.len(),
                tool_declarations: request.tools.len(),
                cache_boundaries: request.cache_boundaries.len(),
                estimated_input_tokens: u64::try_from(bytes / 4).unwrap_or(0),
                estimated_input_method: "serialized_messages_and_tools_bytes_divided_by_four"
                    .to_owned(),
                estimated_input_bytes: u64::try_from(bytes).unwrap_or(u64::MAX),
                request_digest: request_digest.to_string(),
                // Which upstream the request asked for, and which one served it.
                // `requested` is the vendor extension as it went out: for
                // OpenRouter, `openai.chat:provider`. `served` is what the
                // response named, and stays null until Norte exposes it.
                route: RequestRoute {
                    requested: ROUTE_EXTENSION
                        .as_ref()
                        .and_then(|key| request.extensions.get(key))
                        .cloned(),
                    served: Value::Null,
                },
            })
            .unwrap_or_default(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &self,
        session: norte::SessionId,
        turn: u64,
        spec: &ModelSpec,
        started_at: DateTime<Utc>,
        elapsed: std::time::Duration,
        status: RequestStatus,
    ) -> RequestRecord {
        RequestRecord {
            id: Uuid::new_v4().to_string(),
            session: String::new(),
            norte_session: session.to_string(),
            turn,
            provider: spec.provider.clone(),
            model: spec.model.clone(),
            endpoint: Some(spec.endpoint.clone()),
            started_at,
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            first_token_ms: None,
            first_text_ms: None,
            last_token_ms: None,
            http_status: None,
            retry_count: None,
            stream_chunk_count: None,
            max_inter_chunk_gap_ms: None,
            resolved_model: None,
            input_tokens: None,
            output_tokens: None,
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            estimated_input_tokens: self
                .metadata
                .get("estimated_input_tokens")
                .and_then(Value::as_u64),
            cache_hit: false,
            tool_calls: Vec::new(),
            reasoning: self.reasoning.clone(),
            sandbox: self.sandbox,
            sandbox_network: self.sandbox_network,
            params: self.params.clone(),
            extensions: self.extensions.clone(),
            metadata: self.metadata.clone(),
            cost_usd: None,
            finish_reason: None,
            status,
            error: None,
            error_kind: None,
            retry_after_ms: None,
        }
    }
}

struct TelemetryStream {
    inner: ModelStream,
    telemetry: Arc<Telemetry>,
    spec: ModelSpec,
    session: norte::SessionId,
    turn: u64,
    started: Instant,
    started_at: DateTime<Utc>,
    first_token: Option<Duration>,
    first_text: Option<Duration>,
    last_token: Option<Duration>,
    last_chunk: Option<Duration>,
    chunk_count: u64,
    //: Tokens carried by the streamed deltas. Exact when a delta is one token
    //: (vLLM/SGLang style); an upper bound on whitespace runs otherwise.
    delta_tokens: u64,
    //: Chunks that carried visible text, tracked apart from every stream event.
    text_chunk_count: u64,
    max_chunk_gap: Option<Duration>,
    http_status: Option<u16>,
    retry_count: Option<u32>,
    resolved_model: Option<String>,
    usage: Option<Usage>,
    finish_reason: Option<norte_code_wire::FinishReason>,
    tool_calls: Vec<String>,
    status: Option<RequestStatus>,
    error: Option<String>,
    error_kind: Option<norte_code_wire::ErrorKind>,
    retry_after_ms: Option<u64>,
    finished: bool,
    metadata: RequestMetadata,
}

use std::time::Duration;

impl TelemetryStream {
    fn finish(&mut self, status: RequestStatus) {
        if self.finished {
            return;
        }
        self.finished = true;
        let elapsed = self.started.elapsed();
        let mut record = self.metadata.record(
            self.session,
            self.turn,
            &self.spec,
            self.started_at,
            elapsed,
            status,
        );
        record.first_token_ms = self
            .first_token
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX));
        record.last_token_ms = self
            .last_token
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX));
        record.first_text_ms = self
            .first_text
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX));
        record.http_status = self.http_status;
        record.retry_count = self.retry_count;
        record.stream_chunk_count = Some(self.chunk_count);
        record.metadata[metadata_key::TEXT_CHUNK_COUNT] = json!(self.text_chunk_count);
        record.metadata[metadata_key::DELTA_TOKENS] = json!(self.delta_tokens);
        record.max_inter_chunk_gap_ms = self
            .max_chunk_gap
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX));
        record.resolved_model = self
            .resolved_model
            .as_ref()
            .filter(|model| *model != &self.spec.model)
            .cloned();
        record.tool_calls.clone_from(&self.tool_calls);
        if let Some(usage) = &self.usage {
            record.input_tokens = usage.input_tokens;
            record.output_tokens = usage.output_tokens;
            record.reasoning_tokens = usage.reasoning_tokens;
            record.cache_read_tokens = usage.cache_read_tokens;
            record.cache_write_tokens = usage.cache_write_tokens;
            record.cache_hit = usage.cache_read_tokens.unwrap_or(0) > 0;
            record.cost_usd = usage.vendor.get("cost").and_then(Value::as_f64);
            record.metadata["usage"] = serde_json::to_value(usage).unwrap_or(Value::Null);
        }
        record.finish_reason.clone_from(&self.finish_reason);
        record.error.clone_from(&self.error);
        record.error_kind.clone_from(&self.error_kind);
        record.retry_after_ms = self.retry_after_ms;
        record.metadata["engine_events"] = self.telemetry.counter_snapshot();
        self.telemetry.push(record);
    }
}

impl Stream for TelemetryStream {
    type Item = norte::Result<StreamEvent>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(event))) => {
                let elapsed = self.started.elapsed();
                if starts_output(&event) {
                    if self.first_token.is_none() {
                        self.first_token = Some(elapsed);
                    }
                    self.last_token = Some(elapsed);
                }
                if starts_visible_text(&event) && self.first_text.is_none() {
                    self.first_text = Some(elapsed);
                }
                let delta_tokens = delta_tokens(&event);
                if delta_tokens > 0 {
                    self.delta_tokens = self.delta_tokens.saturating_add(delta_tokens);
                }
                if is_stream_chunk(&event) {
                    if let Some(previous) = self.last_chunk {
                        self.max_chunk_gap = Some(
                            self.max_chunk_gap
                                .map_or(elapsed.saturating_sub(previous), |gap| {
                                    gap.max(elapsed.saturating_sub(previous))
                                }),
                        );
                    }
                    self.last_chunk = Some(elapsed);
                    self.chunk_count = self.chunk_count.saturating_add(1);
                    if starts_visible_text(&event) {
                        self.text_chunk_count = self.text_chunk_count.saturating_add(1);
                    }
                }
                match &event {
                    StreamEvent::Usage(usage) => self.usage = Some(usage.clone()),
                    StreamEvent::Finish(reason) => self.finish_reason = Some(finish_reason(reason)),
                    StreamEvent::ToolCallStart { name, .. } => self.tool_calls.push(name.clone()),
                    StreamEvent::ResponseMetadata {
                        http_status,
                        retry_count,
                        resolved_model,
                        ..
                    } => {
                        self.http_status = http_status.or(self.http_status);
                        self.retry_count = retry_count.or(self.retry_count);
                        if let Some(model) =
                            resolved_model.as_ref().filter(|model| !model.is_empty())
                        {
                            self.resolved_model = Some(model.clone());
                        }
                    }
                    _ => {}
                }
                Poll::Ready(Some(Ok(event)))
            }
            Poll::Ready(Some(Err(error))) => {
                self.status = Some(RequestStatus::Error);
                self.error = Some(error.to_string());
                self.error_kind = error_kind(&error);
                self.retry_after_ms = error
                    .retry_after()
                    .map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX));
                if let norte::Error::Provider(provider) = &error {
                    self.http_status = provider.status.or(self.http_status);
                    self.retry_count = Some(provider.transport_retries);
                }
                self.finish(RequestStatus::Error);
                Poll::Ready(Some(Err(error)))
            }
            Poll::Ready(None) => {
                let status = self.status.unwrap_or(RequestStatus::Ok);
                self.finish(status);
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for TelemetryStream {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(self.status.unwrap_or(RequestStatus::Cancelled));
        }
    }
}

fn params_value(params: &norte::GenerationParams) -> Value {
    // Explicit keys, not the serializer: every field is skip_serializing_if
    // none/empty, so the default request serialized to `{}` and the row could
    // not be audited. Nulls here mean "sent nothing", which is the answer.
    serde_json::to_value(RequestParamsRow {
        temperature: params.temperature,
        top_p: params.top_p,
        top_k: params.top_k,
        min_p: params.min_p,
        top_a: params.top_a,
        frequency_penalty: params.frequency_penalty,
        presence_penalty: params.presence_penalty,
        repetition_penalty: params.repetition_penalty,
        logit_bias: params.logit_bias.clone(),
        max_output_tokens: params.max_output_tokens,
        stop_sequences: params.stop_sequences.clone(),
        seed: params.seed,
        output_schema: params.output_schema.is_some(),
        logprobs: params.logprobs,
    })
    .unwrap_or_default()
}

/// Tokens carried by one delta.
///
/// The wire does not say how many tokens a delta holds. A delta built from a
/// tokenizer artifact is exactly one token, so most servers send one token per
/// delta and a whitespace split is exact; a server that coalesces tokens sends
/// fewer deltas and the split is an upper bound. The usage totals stay the
/// authority for the request; this is what makes ms/token possible per delta.
fn delta_tokens(event: &StreamEvent) -> u64 {
    let text = match event {
        StreamEvent::TextDelta { text, .. }
        | StreamEvent::ReasoningDelta { text, .. }
        | StreamEvent::RefusalDelta { text, .. } => text,
        StreamEvent::ToolCallDelta { arguments, .. } => arguments,
        _ => return 0,
    };
    u64::try_from(text.split_whitespace().count()).unwrap_or(u64::MAX)
}

fn starts_output(event: &StreamEvent) -> bool {
    // Only events that carry content count as the first token: the role chunk and
    // empty deltas arrive before anything is generated, and counting them made
    // TTFT equal the whole duration on single-chunk responses.
    is_stream_chunk(event) || matches!(event, StreamEvent::ToolCallStart { .. })
}

fn starts_visible_text(event: &StreamEvent) -> bool {
    matches!(
        event,
        StreamEvent::TextDelta { text, .. } | StreamEvent::RefusalDelta { text, .. }
            if !text.is_empty()
    )
}

fn is_stream_chunk(event: &StreamEvent) -> bool {
    // Counts what tokens can be recovered from: text, reasoning, refusal,
    // tool arguments and media. Starts carry no payload.
    matches!(
        event,
        StreamEvent::TextDelta { text, .. }
            | StreamEvent::ReasoningDelta { text, .. }
            | StreamEvent::RefusalDelta { text, .. }
            if !text.is_empty()
    ) || matches!(
        event,
        StreamEvent::ToolCallDelta { arguments, .. } if !arguments.is_empty()
    ) || matches!(
        event,
        StreamEvent::MediaChunk { bytes, .. } if !bytes.is_empty()
    )
}

fn finish_reason(reason: &norte::FinishReason) -> norte_code_wire::FinishReason {
    use norte_code_wire::FinishReason as Row;
    match reason {
        norte::FinishReason::Stop => Row::Stop,
        norte::FinishReason::ToolCalls => Row::ToolCalls,
        norte::FinishReason::Length => Row::Length,
        norte::FinishReason::ContentFilter => Row::ContentFilter,
        norte::FinishReason::Refusal => Row::Refusal,
        norte::FinishReason::Cancelled => Row::Cancelled,
        norte::FinishReason::Other(other) => Row::Other(other.clone()),
        _ => Row::Other("other".to_owned()),
    }
}

/// The typed kind of a provider failure, as it goes into the telemetry row.
///
/// A report should count rate limits without parsing error messages, so the
/// variant is stored beside the text. A non-provider error has no kind.
fn error_kind(error: &norte::Error) -> Option<norte_code_wire::ErrorKind> {
    use norte::ProviderErrorKind as Kind;
    use norte_code_wire::ErrorKind as Row;
    let kind = match error {
        norte::Error::Provider(provider) => provider.kind,
        _ => return None,
    };
    Some(match kind {
        Kind::RateLimited => Row::RateLimited,
        Kind::QuotaExceeded => Row::QuotaExceeded,
        Kind::InvalidRequest => Row::InvalidRequest,
        Kind::Authentication => Row::Authentication,
        Kind::Permission => Row::Permission,
        Kind::NotFound => Row::NotFound,
        Kind::ContentFilter => Row::ContentFilter,
        Kind::ModelOverloaded => Row::ModelOverloaded,
        Kind::ServerError => Row::ServerError,
        Kind::Transport => Row::Transport,
        Kind::Decode => Row::Decode,
        Kind::Cancelled => Row::Cancelled,
        _ => Row::Other("other".to_owned()),
    })
}

fn reasoning_label(reasoning: ReasoningRequest) -> String {
    match reasoning {
        ReasoningRequest::Automatic => "auto".to_owned(),
        ReasoningRequest::Disabled => "off".to_owned(),
        ReasoningRequest::Effort(effort) => format!("{effort:?}").to_lowercase(),
        ReasoningRequest::Budget(tokens) => format!("budget {tokens}"),
        _ => "unknown".to_owned(),
    }
}

#[cfg(test)]
#[path = "../tests/unit/telemetry.rs"]
mod tests;
