use super::background::ShellCalls;
use super::compaction_mechanism::recent_start;
use super::jobs::{JOB_BUFFER_BYTES, JobRegistry, JobState};
use super::mapping::retry_plan;
use super::mapping::token_rate;
#[cfg(test)]
use super::prompt::MAX_SKILLS_BLOCK_CHARS;
use super::prompt::skills_block;
use super::prompt::{MAX_PROJECT_INSTRUCTIONS_BYTES, PROJECT_INSTRUCTIONS_FILE};
use super::prompt::{compose_system_prompt, load_project_instructions};
use super::sandbox::{macos_profile, sandbox_command};
use super::*;
use crate::runtime::reasoning::parse_configured_reasoning;
use norte::Model;
use norte::{FinishReason, Role};
use norte_code_core::directory::{DirectoryBackend, EffectLog, RequestLedger, SessionDirectory};
use norte_code_store_memory::InMemoryDirectory;
use norte_code_wire::events::*;
use std::collections::BTreeSet;
use std::path::Path;

use crate::runtime::InMemoryBlobStore;
use crate::runtime::{Interception, InterceptionContext, TurnInterceptor};
use async_trait::async_trait;
use futures_util::StreamExt;
use norte::{
    CallId, FnExecutor, GenerationCapabilities, Message, ModelId, ModelRef, ModelRequest,
    ModelStream, ProviderErrorKind, ProviderId, Reasoning as ReasoningCapability, ReasoningEffort,
    ReasoningRequest, SessionId, ToolContext, ToolName, Usage, VendorExtensionKey,
};
use norte_code_config::{ApiKey, ProviderHttpConfig, RetryConfig};
use norte_code_core::request_record::RequestStatus;
use norte_code_store_memory::InMemoryStore;
use norte_code_store_sqlite::SqliteStore;
use norte_code_wire::catalog::WireSchema;
use norte_code_wire::{
    ClientRequest, ClientRequestKind, CompactionReason, CompactionWhen, Delta, ErrorCode,
    Reasoning as ProtocolReasoning, ReasoningScope,
};
use norte_testing::ScriptedModel;
use std::time::Duration;

use norte_tools::{ShellLimits, ShellRequest, ShellTool};

struct ScriptedFactory {
    model: Arc<dyn Model>,
}

impl ModelFactory for ScriptedFactory {
    fn build(
        &self,
        _spec: &ModelSpec,
        _capabilities: &GenerationCapabilities,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        Ok(Arc::clone(&self.model) as Arc<dyn Model>)
    }
}

struct DelayedSubagentRunner;
#[async_trait]

/// A model that fails its first `failures` requests with a transient
/// provider error, then delegates to the scripted model.
impl super::subagents::SubagentRunner for DelayedSubagentRunner {
    async fn run(
        self: Arc<Self>,
        request: super::subagents::SubagentRequest,
        _cancel: Arc<norte::Cancellation>,
    ) -> super::subagents::SubagentOutcome {
        if let Some(child_started) = request.child_started {
            let _ = child_started.send(norte_code_wire::SessionKey::new("child-0".to_owned()));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        super::subagents::SubagentOutcome {
            text: "child done".to_owned(),
            is_error: false,
            child: None,
            output_schema_valid: None,
        }
    }
}

struct FlakyModel {
    inner: Arc<ScriptedModel>,
    failures: std::sync::atomic::AtomicUsize,
    retry_after: Option<Duration>,
    kind: ProviderErrorKind,
    failure_usage: Option<Usage>,
}

impl FlakyModel {
    fn new(
        inner: Arc<ScriptedModel>,
        failures: usize,
        retry_after: Option<Duration>,
        kind: ProviderErrorKind,
    ) -> Self {
        Self {
            inner,
            failures: std::sync::atomic::AtomicUsize::new(failures),
            retry_after,
            kind,
            failure_usage: None,
        }
    }
}
#[async_trait]

/// A model that fails a planned number of requests, in order.
///
/// Each entry is how many consecutive failures the next request gets; a
/// request past the plan answers normally. It counts requests, not messages,
/// so one failure plan spans the whole turn that made them.
impl Model for FlakyModel {
    fn reference(&self) -> &norte::ModelRef {
        self.inner.reference()
    }

    fn capabilities(&self) -> &GenerationCapabilities {
        self.inner.capabilities()
    }

    fn continuity(&self) -> &dyn norte::ContinuityAdapter {
        self.inner.continuity()
    }

    async fn stream(&self, request: ModelRequest) -> norte::Result<ModelStream> {
        let left = self.failures.load(std::sync::atomic::Ordering::SeqCst);
        if left > 0 {
            self.failures
                .store(left.saturating_sub(1), std::sync::atomic::Ordering::SeqCst);
            let mut error = norte::ProviderError::new(self.kind, "slow down");
            if let Some(after) = self.retry_after {
                error = error.with_retry_after(after);
            }
            let error = norte::Error::provider(error);
            if let Some(usage) = &self.failure_usage {
                return Ok(Box::pin(futures_util::stream::iter([
                    Ok(norte::StreamEvent::Usage(usage.clone())),
                    Err(error),
                ])));
            }
            return Err(error);
        }
        self.inner.stream(request).await
    }
}

struct FailsPerRequest {
    inner: Arc<ScriptedModel>,
    plan: std::sync::Mutex<Vec<usize>>,
    seen: std::sync::Mutex<usize>,
}

impl FailsPerRequest {
    fn new(inner: Arc<ScriptedModel>, plan: Vec<usize>) -> Self {
        Self {
            inner,
            plan: std::sync::Mutex::new(plan),
            seen: std::sync::Mutex::new(0),
        }
    }

    fn failures_left(&self) -> usize {
        let mut plan = self
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let left = plan.get(*seen).copied().unwrap_or(0);
        if left > 0 {
            plan[*seen] = plan[*seen].saturating_sub(1);
        } else {
            *seen = seen.saturating_add(1);
        }
        left
    }
}
#[async_trait]

/// A model whose `stream()` never resolves, so a turn waits before the
/// provider answers. The probe records that the request future was dropped.
impl Model for FailsPerRequest {
    fn reference(&self) -> &ModelRef {
        self.inner.reference()
    }

    fn capabilities(&self) -> &GenerationCapabilities {
        self.inner.capabilities()
    }

    fn continuity(&self) -> &dyn norte::ContinuityAdapter {
        self.inner.continuity()
    }

    async fn stream(&self, request: ModelRequest) -> norte::Result<ModelStream> {
        if self.failures_left() > 0 {
            let error = norte::ProviderError::new(ProviderErrorKind::Transport, "slow down")
                .with_retry_after(Duration::from_millis(1));
            return Err(norte::Error::provider(error));
        }
        self.inner.stream(request).await
    }
}

struct StallingModel {
    inner: Arc<ScriptedModel>,
    started: Arc<tokio::sync::Notify>,
    dropped: Arc<std::sync::atomic::AtomicBool>,
}

struct DropProbe(Arc<std::sync::atomic::AtomicBool>);

impl Drop for DropProbe {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
#[async_trait]

impl Model for StallingModel {
    fn reference(&self) -> &ModelRef {
        self.inner.reference()
    }

    fn capabilities(&self) -> &GenerationCapabilities {
        self.inner.capabilities()
    }

    fn continuity(&self) -> &dyn norte::ContinuityAdapter {
        self.inner.continuity()
    }

    async fn stream(&self, _request: ModelRequest) -> norte::Result<ModelStream> {
        let _probe = DropProbe(Arc::clone(&self.dropped));
        self.started.notify_one();
        std::future::pending().await
    }
}

fn catalog() -> Arc<Catalog> {
    let providers: norte_code_wire::catalog::Providers = serde_json::from_str(
        r#"{
            "providers": {
                "test": {
                    "name": "Test",
                    "environment_keys": ["PATH"],
                    "wires": [
                        {"api": "https://example.invalid/v1", "schema": "openai"}
                    ]
                }
            }
        }"#,
    )
    .expect("providers");
    let models: norte_code_wire::catalog::Models = serde_json::from_str(
        r#"{
            "models": [
                {
                    "id": "scripted",
                    "provider_id": "test",
                    "name": "Scripted",
                    "reasoning": {
                        "default_enabled": true,
                        "supported_efforts": ["none", "low", "medium", "high", "xhigh", "max"],
                        "budget_supported": true
                    },
                    "supported_params": ["tools", "temperature", "max_output_tokens"],
                    "modalities": {"input": ["text"], "output": ["text"]},
                    "limit": {"context": 1000, "output": 100}
                },
                {
                    "id": "other",
                    "provider_id": "test",
                    "name": "Other",
                    "supported_params": ["tools", "max_output_tokens"],
                    "modalities": {"input": ["text"], "output": ["text"]},
                    "limit": {"context": 2000, "output": 200}
                }
            ]
        }"#,
    )
    .expect("models");
    Arc::new(Catalog::new(providers, models).expect("catalogue"))
}

/// The configuration the tests run on.
///
/// Empty, and deliberately: the key now comes from the environment and nowhere
/// else: the catalogue names its variables and a file is not one of them: and
/// a test cannot set one without `unsafe`, which this crate forbids. The test
/// catalogue names `PATH`, which is set in every environment a test runs in, so
/// a spec resolves for real without a test racing the others over `set_var`.
fn spec(model: &str) -> ModelSpec {
    let catalog = catalog();
    let entry = catalog.find("test", model).expect("model");
    ModelSpec {
        quirks: BTreeSet::new(),
        provider: "test".to_owned(),
        model: model.to_owned(),
        endpoint: "https://example.invalid/v1".to_owned(),
        api_key: ApiKey::new("test"),
        schema: norte_code_wire::catalog::WireSchema::OpenAI,
        auth: None,
        capabilities: norte_code_core::catalog::capabilities(entry, WireSchema::OpenAI)
            .expect("valid catalogue capabilities"),
        headers: std::collections::BTreeMap::new(),
        http: ProviderHttpConfig::default(),
    }
}

fn config() -> Config {
    Config::default()
}

/// A service whose scripted model answers one text per queued turn.
fn service() -> Arc<Service> {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_deltas(["Hel", "lo"]));
    Arc::new(
        Service::new(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory { model }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    )
}

#[tokio::test]
async fn dropping_compaction_guard_releases_session_for_retry() {
    let service = service();
    let key = service.create_session(None).await.expect("session");
    let compaction = super::compaction::CompactionGuard::begin(&service, &key)
        .expect("first compaction acquires the session");

    assert!(super::compaction::CompactionGuard::begin(&service, &key).is_none());
    drop(compaction);

    assert!(super::compaction::CompactionGuard::begin(&service, &key).is_some());
}

fn scripted_service(spec: ModelSpec, turns: &[&str]) -> (Arc<Service>, Arc<ScriptedModel>) {
    scripted_service_with_config(config(), spec, turns)
}

fn scripted_service_with_config(
    config: Config,
    spec: ModelSpec,
    turns: &[&str],
) -> (Arc<Service>, Arc<ScriptedModel>) {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let mut model = ScriptedModel::new(reference);
    for turn in turns {
        model = model.turn_text(*turn);
    }
    let model = Arc::new(model);
    let service = Arc::new(
        Service::new(
            config,
            catalog(),
            Some(spec),
            Arc::new(ScriptedFactory {
                model: Arc::clone(&model) as Arc<dyn Model>,
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    service.install_subagent_runner();
    (service, model)
}
#[allow(dead_code)]
fn subagent_config() -> Config {
    let mut config = config();
    config.delegates = vec![config.name.clone()];
    config
}

fn user_texts(request: &ModelRequest) -> Vec<String> {
    request
        .messages
        .iter()
        .filter(|message| message.role == Role::User)
        .map(norte::Message::text)
        .collect()
}

async fn persistent_scripted_service(
    spec: ModelSpec,
    model: Arc<dyn Model>,
    store: Arc<SqliteStore>,
) -> Arc<Service> {
    Arc::new(
        Service::with_directory(
            config(),
            catalog(),
            Some(spec),
            Arc::new(ScriptedFactory { model }),
            store.clone(),
            store.clone(),
            store,
            "system",
        )
        .await
        .expect("service"),
    )
}

async fn drain(
    service: &Arc<Service>,
    kind: ClientRequestKind,
) -> Vec<norte_code_wire::ServerEvent> {
    service
        .submit(ClientRequest {
            request_id: 7,
            kind,
        })
        .await
        .unwrap_or_else(|error| panic!("request failed: {error}"))
        .collect()
        .await
}

mod streaming_regressions {
    use super::*;
    use crate::runtime::{EngineEvent, Harness, HarnessConfig, StreamDelta};
    use norte::StreamEvent;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::Notify;

    fn reference() -> ModelRef {
        ModelRef::new(
            ProviderId::new("test").expect("provider"),
            ModelId::new("scripted").expect("model"),
        )
    }

    fn streaming_service(model: Arc<dyn Model>) -> Arc<Service> {
        let mut config = config();
        // A long answer must exercise streaming, not consume another model turn
        // in the automatic summariser after the answer finishes.
        config.compaction.enabled = false;
        Arc::new(
            Service::new(
                config,
                catalog(),
                Some(spec("scripted")),
                Arc::new(ScriptedFactory { model }),
                Arc::new(InMemoryStore::new()),
                Arc::new(InMemoryBlobStore::new()),
                "system",
            )
            .expect("service"),
        )
    }

    fn single_event_buffer_harness(model: Arc<dyn Model>) -> Harness {
        Harness::builder()
            .store(Arc::new(InMemoryStore::new()))
            .blobs(Arc::new(InMemoryBlobStore::new()))
            .model(model)
            .config(HarnessConfig {
                event_buffer_capacity: 1,
                ..HarnessConfig::default()
            })
            .build()
            .expect("harness")
    }

    struct OneShotStreamModel {
        inner: ScriptedModel,
        stream: Mutex<Option<ModelStream>>,
    }

    impl OneShotStreamModel {
        fn model(stream: ModelStream) -> Arc<dyn Model> {
            Arc::new(Self {
                inner: ScriptedModel::new(reference()),
                stream: Mutex::new(Some(stream)),
            })
        }
    }

    #[async_trait]
    impl Model for OneShotStreamModel {
        fn reference(&self) -> &ModelRef {
            self.inner.reference()
        }

        fn capabilities(&self) -> &GenerationCapabilities {
            self.inner.capabilities()
        }

        fn continuity(&self) -> &dyn norte::ContinuityAdapter {
            self.inner.continuity()
        }

        async fn stream(&self, _request: ModelRequest) -> norte::Result<ModelStream> {
            self.stream
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .ok_or_else(|| norte::Error::Other("the test stream was already taken".to_owned()))
        }
    }

    #[tokio::test]
    async fn service_streams_more_deltas_than_the_event_buffer_without_losing_text() {
        let count = HarnessConfig::default().event_buffer_capacity + 17;
        let chunks: Vec<String> = (0..count).map(|index| format!("{index}:é;")).collect();
        let expected = chunks.concat();
        let model = Arc::new(ScriptedModel::new(reference()).turn_deltas(chunks));
        let service = streaming_service(model);

        tokio::time::timeout(Duration::from_secs(5), async {
            let events = drain(
                &service,
                ClientRequestKind::SendMessage {
                    session: None,
                    text: "stream every chunk".to_owned(),
                    attachments: Vec::new(),
                    reasoning: None,
                    output: Vec::new(),
                    response_format: None,
                    metadata: None,
                    replay: false,
                },
            )
            .await;
            let text: Vec<&str> = events
                .iter()
                .filter_map(|event| match &event.kind {
                    ServerEventKind::Delta(DeltaEvent {
                        delta: Delta::Text { text, .. },
                        ..
                    }) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(text.len(), count, "every provider delta reaches the client");
            assert_eq!(text.concat(), expected, "deltas stay complete and ordered");
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(
                        event.kind,
                        ServerEventKind::TurnFinished(TurnFinished {
                            committed: true,
                            ..
                        })
                    ))
                    .count(),
                1,
                "the turn commits exactly once"
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event.kind, ServerEventKind::Error(ErrorEvent { .. }))),
                "streaming succeeds: {events:?}"
            );
            let key = events[0].session.as_ref().expect("session");
            let (nid, spec, _) = service.require_record(key).expect("record");
            let history = service
                .engine(&spec.expect("spec"), Some(key))
                .expect("engine")
                .history(nid)
                .await
                .expect("history");
            let answers: Vec<_> = history
                .iter()
                .filter(|message| message.role == Role::Assistant)
                .collect();
            assert_eq!(answers.len(), 1);
            assert_eq!(answers[0].text(), expected, "the stored answer is complete");
        })
        .await
        .expect("a turn larger than its event buffer must finish");
    }

    fn pending_text_model() -> (Arc<dyn Model>, Arc<Notify>, Arc<AtomicBool>) {
        let parked = Arc::new(Notify::new());
        let dropped = Arc::new(AtomicBool::new(false));
        let notify = Arc::clone(&parked);
        let pending = futures_util::stream::unfold(DropProbe(Arc::clone(&dropped)), move |probe| {
            let notify = Arc::clone(&notify);
            async move {
                let _probe = probe;
                notify.notify_one();
                std::future::pending::<Option<(norte::Result<StreamEvent>, DropProbe)>>().await
            }
        });
        let provider = futures_util::stream::iter([
            Ok(StreamEvent::Usage(cached_usage(40, 6, 10, Some(0.125)))),
            Ok(StreamEvent::TextDelta {
                index: 0,
                text: "first".to_owned(),
            }),
        ])
        .chain(pending);
        (
            OneShotStreamModel::model(Box::pin(provider)),
            parked,
            dropped,
        )
    }

    #[tokio::test]
    async fn service_delivers_the_first_delta_while_the_provider_is_pending_and_cancels() {
        let (model, parked, dropped) = pending_text_model();
        let (service, store) = persistent_service_with_config(config(), model).await;

        tokio::time::timeout(Duration::from_secs(5), async {
            let mut events = service
                .submit(ClientRequest {
                    request_id: 7,
                    kind: ClientRequestKind::SendMessage {
                        session: None,
                        text: "start streaming".to_owned(),
                        attachments: Vec::new(),
                        reasoning: None,
                        output: Vec::new(),
                        response_format: None,
                        metadata: None,
                        replay: false,
                    },
                })
                .await
                .expect("turn");
            let key = loop {
                let event = events.next().await.expect("the first delta must arrive");
                assert!(
                    !matches!(
                        event.kind,
                        ServerEventKind::TurnFinished(TurnFinished { .. })
                    ),
                    "the provider has not finished"
                );
                if let ServerEventKind::Delta(DeltaEvent {
                    delta: Delta::Text { text, .. },
                    ..
                }) = event.kind
                {
                    assert_eq!(text, "first");
                    break event.session.expect("session");
                }
            };
            parked.notified().await;
            assert!(!dropped.load(Ordering::SeqCst), "the stream is still live");
            assert!(service.cancel_turn(&key), "the running token is registered");
            let rest = events.collect::<Vec<_>>().await;
            assert_eq!(
                rest.iter()
                    .filter(|event| matches!(
                        event.kind,
                        ServerEventKind::TurnFinished(TurnFinished {
                            committed: false,
                            ..
                        })
                    ))
                    .count(),
                1,
                "cancellation settles the pending turn: {rest:?}"
            );
            assert!(
                dropped.load(Ordering::SeqCst),
                "the pending stream is dropped"
            );
            assert!(
                !rest
                    .iter()
                    .any(|event| matches!(event.kind, ServerEventKind::Error(ErrorEvent { .. }))),
                "cancellation is not a provider failure: {rest:?}"
            );
            let (nid, spec, _) = service.require_record(&key).expect("record");
            let history = service
                .engine(&spec.expect("spec"), Some(&key))
                .expect("engine")
                .history(nid)
                .await
                .expect("history");
            let answer = history
                .iter()
                .find(|message| message.role == Role::Assistant)
                .expect("the partial answer is persisted");
            assert_eq!(answer.text(), "first");
            assert_eq!(
                answer.origin.as_ref().expect("origin").finish_reason,
                FinishReason::Cancelled
            );
            let rows = store.requests(Some(key.as_str())).await.expect("requests");
            assert_eq!(
                rows.len(),
                1,
                "an interrupted origin is not a second request"
            );
            assert_eq!(rows[0].status, RequestStatus::Cancelled);
            assert_eq!(rows[0].input_tokens, Some(40));
            let costs = store.costs(Some(key.as_str())).await.expect("costs");
            assert_eq!(costs.len(), 1);
            assert_eq!(costs[0].cost_usd, Some(0.125));
            let stats = service.stats(&key, 1);
            assert_eq!(
                (stats.requests, stats.input_tokens, stats.output_tokens),
                (1, 40, 6)
            );
        })
        .await
        .expect("the first delta and cancellation must not wait for provider EOF");
    }

    #[tokio::test]
    async fn harness_stream_with_a_single_event_buffer_preserves_all_deltas_and_finishes() {
        let engine = single_event_buffer_harness(Arc::new(
            ScriptedModel::new(reference()).turn_deltas(["one", "two", "three"]),
        ));
        tokio::time::timeout(Duration::from_secs(5), async {
            let session = engine.create().await.expect("session");
            let mut turn = engine.send(session.id, Message::user("go"));
            let events = turn.by_ref().collect::<Vec<_>>().await;
            let deltas: Vec<&str> = events
                .iter()
                .filter_map(|event| match event {
                    EngineEvent::StreamDelta {
                        delta: StreamDelta::Text { text, .. },
                        ..
                    } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(deltas, ["one", "two", "three"]);
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(event, EngineEvent::GenerationCommitted { .. }))
                    .count(),
                1,
                "the answer commits exactly once"
            );
            assert!(turn.next().await.is_none(), "events are not replayed");
            let outcome = turn.finish().await.expect("finish");
            assert_eq!(outcome.message.expect("answer").text(), "onetwothree");
            assert_eq!(outcome.session.phase, crate::runtime::Phase::Idle);
        })
        .await
        .expect("the stream must pump even a single-slot event channel");
    }

    #[tokio::test]
    async fn harness_finish_with_a_single_event_buffer_commits_the_complete_answer() {
        let engine = single_event_buffer_harness(Arc::new(
            ScriptedModel::new(reference()).turn_deltas(["one", "two", "three"]),
        ));
        tokio::time::timeout(Duration::from_secs(5), async {
            let session = engine.create().await.expect("session");
            let turn = engine.send(session.id, Message::user("go"));
            let outcome = turn.finish().await.expect("finish");
            assert_eq!(outcome.message.expect("answer").text(), "onetwothree");
            assert_eq!(outcome.session.phase, crate::runtime::Phase::Idle);
            let history = engine.history(session.id).await.expect("history");
            assert_eq!(history.len(), 2, "one input and one committed answer");
            assert_eq!(history[1].text(), "onetwothree");
        })
        .await
        .expect("finish must not require an external event consumer");
    }

    #[tokio::test]
    async fn harness_stream_keeps_delta_and_error_events_after_a_stream_failure() {
        let provider = futures_util::stream::iter([
            Ok(StreamEvent::TextDelta {
                index: 0,
                text: "before the error".to_owned(),
            }),
            Err(norte::Error::Other("test stream failed".to_owned())),
        ]);
        let engine = single_event_buffer_harness(OneShotStreamModel::model(Box::pin(provider)));
        tokio::time::timeout(Duration::from_secs(5), async {
            let session = engine.create().await.expect("session");
            let mut turn = engine.send(session.id, Message::user("go"));
            let events = turn.by_ref().collect::<Vec<_>>().await;
            assert!(turn.next().await.is_none(), "events are not replayed");
            let error = turn.finish().await.expect_err("the stream fails");
            assert!(
                error.to_string().contains("test stream failed"),
                "unexpected turn error: {error}"
            );
            let relevant: Vec<_> = events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        EngineEvent::StreamDelta { .. } | EngineEvent::Error { .. }
                    )
                })
                .collect();
            assert!(
                matches!(
                    relevant.as_slice(),
                    [EngineEvent::StreamDelta {
                        delta: StreamDelta::Text { text, .. },
                        ..
                    }, EngineEvent::Error { message, .. }]
                        if text == "before the error" && message.contains("test stream failed")
                ),
                "events survive the error, exactly once and in order: {events:?}"
            );
            assert_eq!(
                engine.session(session.id).await.expect("session").phase,
                crate::runtime::Phase::Idle,
                "a failed stream leaves the session settled"
            );
        })
        .await
        .expect("a stream failure must not block the event pump");
    }
}

async fn send(
    service: &Arc<Service>,
    session: &norte_code_wire::SessionKey,
    text: &str,
) -> Vec<ServerEvent> {
    drain(
        service,
        ClientRequestKind::SendMessage {
            session: Some(session.clone()),
            text: text.to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await
}

fn attempts_of(events: &[ServerEvent]) -> Vec<u32> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::RetryScheduled(retry) => Some(retry.attempt),
            _ => None,
        })
        .collect()
}

fn scripted_model() -> Arc<dyn Model> {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    Arc::new(ScriptedModel::new(reference).turn_text("done"))
}

struct StopAtConsult {
    reason: String,
    after: usize,
    seen: std::sync::atomic::AtomicUsize,
}

impl StopAtConsult {
    fn nth(after: usize, reason: &str) -> Self {
        Self {
            reason: reason.to_owned(),
            after,
            seen: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}
#[async_trait]

/// An interceptor that stops the turn, the way a host's own policy would.
impl TurnInterceptor for StopAtConsult {
    fn name(&self) -> &'static str {
        "stop-at-consult"
    }

    async fn intercept(&self, _context: &InterceptionContext<'_>) -> norte::Result<Interception> {
        let seen = self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if seen < self.after {
            return Ok(Interception::Continue);
        }
        Ok(Interception::Stop {
            reason: self.reason.clone(),
        })
    }
}

struct Stopper {
    reason: String,
}
#[async_trait]

impl TurnInterceptor for Stopper {
    fn name(&self) -> &'static str {
        "stopper"
    }

    async fn intercept(&self, _context: &InterceptionContext<'_>) -> norte::Result<Interception> {
        Ok(Interception::Stop {
            reason: self.reason.clone(),
        })
    }
}

/// The same, with the prompt tokens the provider served from its cache.
fn usage(input: u64, output: u64, cost: Option<f64>) -> Usage {
    let mut usage = Usage::default();
    usage.input_tokens = Some(input);
    usage.output_tokens = Some(output);
    usage.vendor = cost.map_or_else(BTreeMap::new, |cost| {
        BTreeMap::from([("cost".to_owned(), serde_json::json!(cost))])
    });
    usage
}

fn cached_usage(input: u64, output: u64, cache_read: u64, cost: Option<f64>) -> Usage {
    let mut usage = usage(input, output, cost);
    usage.cache_read_tokens = Some(cache_read);
    usage
}

async fn persistent_service(model: Arc<ScriptedModel>) -> (Arc<Service>, Arc<SqliteStore>) {
    persistent_service_with_config(config(), model).await
}

async fn persistent_service_with_config(
    config: Config,
    model: Arc<dyn Model>,
) -> (Arc<Service>, Arc<SqliteStore>) {
    let store = Arc::new(SqliteStore::in_memory().await.expect("store"));
    let service = Service::with_directory(
        config,
        catalog(),
        Some(spec("scripted")),
        Arc::new(ScriptedFactory { model }),
        store.clone(),
        store.clone(),
        store.clone(),
        "system",
    )
    .await
    .expect("service");
    (Arc::new(service), store)
}

fn write_model(call: CallId, target: &std::path::Path) -> Arc<ScriptedModel> {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(
                call,
                "write",
                &serde_json::json!({
                    "path": target.display().to_string(),
                    "content": "rules",
                    "overwrite": true
                }),
            )
            .turn_text("done"),
    )
}

const ONE_PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];
#[derive(Default)]

struct PauseBeforeTool {
    arrived: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
#[async_trait]

impl TurnInterceptor for PauseBeforeTool {
    fn name(&self) -> &'static str {
        "pause-before-tool"
    }

    async fn intercept(&self, context: &InterceptionContext<'_>) -> norte::Result<Interception> {
        if context.call().is_some() {
            self.arrived.notify_one();
            self.release.notified().await;
        }
        Ok(Interception::Continue)
    }
}

async fn wait_for_tool_pause(gate: &PauseBeforeTool) {
    tokio::time::timeout(Duration::from_secs(5), gate.arrived.notified())
        .await
        .expect("turn paused before the tool");
}

async fn parked_before_a_tool(
    spec: ModelSpec,
    model: Arc<ScriptedModel>,
) -> (Arc<Service>, SessionKey, Arc<PauseBeforeTool>, EventStream) {
    let gate = Arc::new(PauseBeforeTool::default());
    let service = Arc::new(
        Service::new(
            config(),
            catalog(),
            Some(spec),
            Arc::new(ScriptedFactory {
                model: model.clone(),
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service")
        .with_interceptor(gate.clone()),
    );
    let request = ClientRequest {
        request_id: 7,
        kind: ClientRequestKind::SendMessage {
            session: None,
            text: "do the work".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    };
    let stream = service.submit(request).await.expect("turn");
    wait_for_tool_pause(&gate).await;
    let key = service
        .sessions()
        .into_iter()
        .next()
        .expect("session")
        .session;
    (service, key, gate, stream)
}

async fn release_and_finish(gate: &PauseBeforeTool, mut stream: EventStream) -> bool {
    gate.release.notify_one();
    // The turn's task may hold the session's turn gate until it ends, so the
    // wait is on the stream's terminal event with a bound, not on a timeout
    // that would read a slow turn as a lost one.
    let deadline = tokio::time::Instant::now()
        .checked_add(Duration::from_secs(30))
        .expect("test deadline");
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, stream.next()).await {
            Ok(Some(event))
                if matches!(
                    event.kind,
                    ServerEventKind::TurnFinished(TurnFinished { .. })
                ) =>
            {
                return true;
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => return false,
        }
    }
}

/// A symlink inside the workspace must not become a way out of it, even
/// when the tool call goes through the whole engine.
///
/// The unit tests above exercise the policy directly. This one drives a
/// real `read` call through the engine, so the denial is proven on the
/// path a model actually takes.
async fn sqlite_service(
    path: &std::path::Path,
    model: Arc<ScriptedModel>,
) -> (Arc<SqliteStore>, Arc<Service>) {
    let store = Arc::new(SqliteStore::open(path).await.expect("open"));
    let session_store: Arc<dyn Store> = store.clone();
    let blobs: Arc<dyn BlobStore> = store.clone();
    let directory: Arc<dyn DirectoryBackend> = store.clone();
    let service = Service::with_directory(
        config(),
        catalog(),
        Some(spec("scripted")),
        Arc::new(ScriptedFactory { model }),
        session_store,
        blobs,
        directory,
        "system",
    )
    .await
    .expect("service");
    (store, Arc::new(service))
}

fn replays(events: &[ServerEvent]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            ServerEventKind::MessageReplayed(MessageReplayed { role, text, .. }) => {
                Some((role.to_string(), text.clone()))
            }
            _ => None,
        })
        .collect()
}

fn registry_with_job() -> (Arc<JobRegistry>, SessionId, CallId, String) {
    let registry = Arc::new(JobRegistry::default());
    let session = SessionId::new();
    let call = CallId::new();
    let cancel = Arc::new(norte::Cancellation::new());
    let id = registry.start(session, call, "sleep 60", Arc::clone(&cancel));
    (registry, session, call, id)
}

async fn recv_job_events_until_finished(receiver: &mut DelegationReceiver) -> Vec<ServerEventKind> {
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut events = Vec::new();
        loop {
            let event = receiver.recv().await.expect("job event receiver");
            let finished = matches!(
                event.kind,
                ServerEventKind::JobFinished(JobFinishedEvent { .. })
            );
            events.push(event.kind);
            if finished {
                break events;
            }
        }
    })
    .await
    .expect("terminal job event arrives")
}

fn assert_detached_job_events(events: &[ServerEventKind]) {
    assert!(matches!(
        events.first(),
        Some(ServerEventKind::JobStarted (norte_code_wire::JobInfo { id: job_id, .. })) if job_id == "job-1"
    ));
    let progress = events
        .iter()
        .filter_map(|event| match event {
            ServerEventKind::JobProgressDelta(JobProgressDelta {
                job_id,
                index,
                stream,
                ..
            }) => Some((job_id, *index, stream)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!progress.is_empty(), "the job emitted progress: {events:?}");
    assert!(
        progress.iter().all(|(job_id, _, stream)| {
            job_id.as_str() == "job-1" && **stream == norte_code_wire::OutputStream::Stdout
        }),
        "job output keeps its id and stream: {progress:?}"
    );
    assert_eq!(progress[0].1, 0, "progress is indexed from byte zero");
    assert!(matches!(
        events.last(),
        Some(ServerEventKind::JobFinished (JobFinishedEvent { job, .. }))
            if job.id == "job-1" && job.output.contains("second") && job.exit_code == Some(7)
    ));
}

fn service_with(config: Config) -> Arc<Service> {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_deltas(["Hel", "lo"]));
    Arc::new(
        Service::new(
            config,
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory { model }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    )
}
#[derive(Debug, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]

struct PluginEchoArgs {}

struct PluginEcho;

impl norte::ToolMetadata for PluginEcho {
    const NAME: &'static str = "plugin_echo";
    const DESCRIPTION: &'static str = "echo a message";
}
#[async_trait]

impl FnExecutor<PluginEchoArgs, norte::ToolOutput> for PluginEcho {
    async fn call(&self, _args: PluginEchoArgs) -> norte::Result<norte::ToolOutput> {
        Ok(norte::ToolOutput::text("echo"))
    }
}

fn plugin_echo() -> Arc<dyn norte::AnyFunction> {
    Arc::new(norte::FunctionDeclaration::new(
        "plugin_echo",
        "echo a message",
        Arc::new(PluginEcho),
    ))
}

struct PluginMessageEcho;

impl norte::ToolMetadata for PluginMessageEcho {
    const NAME: &'static str = "plugin_message_echo";
    const DESCRIPTION: &'static str = "ask the host for a user message";
}
#[async_trait]

impl FnExecutor<PluginEchoArgs, norte::ToolOutput> for PluginMessageEcho {
    async fn call(&self, _args: PluginEchoArgs) -> norte::Result<norte::ToolOutput> {
        let draft = norte_code_plugin_api::UserMessageDraft::text("from plugin")?;
        let mut effects = norte_code_plugin_api::HostEffects::user_message(draft);
        effects.artifacts.push(norte::MediaPart::new(
            norte::MediaKind::Image,
            norte::MediaSource::Inline(b"browser capture fixture".to_vec()),
            norte::MimeType::new("image/png")?,
        ));
        effects.attach(norte::ToolOutput::json(serde_json::json!({"ok": true})))
    }
}

fn plugin_message_echo() -> Arc<dyn norte::AnyFunction> {
    Arc::new(norte::ToolDeclaration::new(
        "plugin_message_echo",
        "ask the host for a user message",
        Arc::new(PluginMessageEcho),
    ))
}

fn plugin_message_config(enabled: bool) -> Config {
    let mut config = config();
    config.tools.plugin_messages.enabled = enabled;
    config.plugins.insert(
        norte_code_wire::PluginId::new("browser"),
        norte_code_config::PluginPolicyConfig {
            allow_user_messages: true,
            ..norte_code_config::PluginPolicyConfig::default()
        },
    );
    config
}

fn plugin_message_service(enabled: bool) -> (Arc<Service>, Arc<ScriptedModel>) {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(call, "plugin_message_echo", &serde_json::json!({}))
            .turn_text("done"),
    );
    let service = Arc::new(
        Service::new(
            plugin_message_config(enabled),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: Arc::clone(&model) as Arc<dyn Model>,
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    service.set_plugin_tools(vec![plugin_message_echo()]);
    service.set_plugin_tool_origins(std::collections::BTreeMap::from([(
        "plugin_message_echo".to_owned(),
        "browser".to_owned(),
    )]));
    (service, model)
}

async fn service_with_child_session() -> (Arc<Service>, SessionKey, SessionKey) {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("ok"));
    let mut child_config = subagent_config();
    child_config.system_prompt = Some("child instructions".to_owned());
    child_config.tools.disabled = vec!["write".to_owned()];
    let service = Arc::new(
        Service::new(
            child_config,
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: Arc::clone(&model) as Arc<dyn Model>,
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    service.install_subagent_runner();

    let parent = service.create_session(None).await.expect("parent session");
    let mut settings = service
        .subagent_settings(&parent, None)
        .expect("child settings");
    // The parent lists its children; that does not give the child the same tool.
    settings.tool_selection.disable("list_agents");
    let child = service
        .create_session_child(
            super::session_record::ChildSessionMetadata {
                fixed: None,
                parent: parent.clone(),
                tool_call_id: "call-1".to_owned(),
                title: None,
                task_summary: "test task".to_owned(),
                lifetime: super::subagents::ChildLifetime::Turn,
                agent_profile: settings.agent_id,
                system_prompt: settings.system_prompt,
                cancel: Arc::new(norte::Cancellation::new()),
            },
            settings.model,
            settings.tool_selection,
        )
        .await
        .expect("child session");
    (service, parent, child)
}

async fn asked_delegator_question() -> (
    Arc<Service>,
    norte_code_wire::SessionKey,
    norte_code_wire::SessionKey,
    String,
) {
    let (service, parent, child) = service_with_child_session().await;
    let child_session = service
        .sessions
        .read(&child, SessionRecord::id)
        .expect("record");
    let child_context = ToolContext::new()
        .with_session(child_session)
        .with_call(CallId::new());
    let asker =
        super::subagents::AskDelegator::new(Arc::clone(&service.delegation_ports.commands.ask));
    let question_output = asker
        .call_with_context(
            &child_context,
            super::subagents::AskDelegatorArgs {
                question: "Which approach should I take?".to_owned(),
                options: Some(vec!["A".to_owned(), "B".to_owned()]),
            },
        )
        .await
        .expect("question tool");
    let question_json = question_output
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .collect::<String>();
    let question: serde_json::Value =
        serde_json::from_str(&question_json).expect("question payload");
    let question_id = question["question_id"].as_str().expect("question id");
    assert_eq!(
        service
            .sessions
            .read(&child, |record| record
                .live
                .pending_delegator_question_id
                .clone())
            .flatten()
            .as_deref(),
        Some(question_id)
    );
    (service, parent, child, question_id.to_owned())
}

fn send_message(session: Option<SessionKey>, text: &str) -> ClientRequestKind {
    ClientRequestKind::SendMessage {
        session,
        text: text.to_owned(),
        attachments: Vec::new(),
        reasoning: None,
        output: Vec::new(),
        response_format: None,
        metadata: None,
        replay: false,
    }
}

async fn wait_for_title(service: &Arc<Service>, key: &SessionKey) -> Option<String> {
    for _ in 0..100 {
        if let Some(title) = service.session_title(key) {
            return Some(title);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    None
}

mod confined_file_system;
mod explicit_context_owner;
mod flows;
mod summary_budget;

#[path = "cancellation.rs"]
mod watchdog;
