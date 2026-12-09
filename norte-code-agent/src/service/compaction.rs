//! Compaction trigger, layer and history helpers.
//!
//! A compaction rewrites a long transcript as a handoff summary and seeds a
//! fresh Norte session with it, so the context keeps fitting the window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::runtime::EngineEvent;
use async_trait::async_trait;
use norte::{
    Continuation, Layer, LayerContext, Message, MessageStatus, ModelRequest, ModelStream, Role,
    ShortCircuitReason,
};
use norte_code_store_memory::InMemoryStore;
use norte_code_wire::{CompactionReason, ServerEvent, ServerEventKind, SessionKey};

use super::mapping::{emit, reported_cost, single};
use super::models::resolve_reasoning;
use super::{CostRecord, ModelSpec, Service, ServiceError};

impl Service {
    /// Checks whether the session has crossed the automatic compaction
    /// threshold at a turn boundary. Eager mode uses [`CompactionGate`] to make
    /// the same decision before a model request inside a turn.
    #[allow(clippy::cast_precision_loss)]
    pub(super) async fn compaction_due(
        &self,
        key: &SessionKey,
        spec: &ModelSpec,
        nid: norte::SessionId,
    ) -> Result<bool, ServiceError> {
        if !self.config().compaction.enabled {
            return Ok(false);
        }
        if self
            .lock_sessions()
            .get(key)
            .is_none_or(|record| record.live.compacting)
        {
            return Ok(false);
        }
        let Some(max_context) = spec.capabilities.max_context else {
            return Ok(false);
        };
        let engine = self.engine(spec, Some(key))?;
        let state = engine.session(nid).await?;
        if state.phase != crate::runtime::Phase::Idle {
            return Ok(false);
        }
        let history = engine.history(nid).await?;
        let baseline = self
            .lock_sessions()
            .get(key)
            .map_or(0, |record| record.durable.compaction_baseline);
        if history.len() <= baseline
            || history.len() <= self.config().compaction.keep_recent.saturating_add(1)
        {
            return Ok(false);
        }
        let used = used_context(&history);
        Ok(used as f64 >= max_context as f64 * self.config().compaction.threshold)
    }

    /// Runs one compaction and reports its events, including a failure.
    ///
    /// With a sender, the start is emitted before the work and omitted from the
    /// returned events. Without one, both events are returned for manual replay.
    pub(super) async fn perform_compaction(
        &self,
        request_id: u64,
        key: &SessionKey,
        reason: &str,
        sender: Option<&tokio::sync::mpsc::Sender<ServerEvent>>,
    ) -> Result<Vec<ServerEvent>, ServiceError> {
        let _guard = CompactionGuard::begin(self, key).ok_or_else(|| {
            ServiceError::Compaction("another compaction is already running".to_owned())
        })?;
        let started = ServerEvent::new(
            request_id,
            Some(key.clone()),
            ServerEventKind::CompactionStarted(norte_code_wire::CompactionStarted {
                reason: match reason {
                    "manual" => CompactionReason::Manual,
                    _ => CompactionReason::Threshold,
                },
            }),
        );
        let mut events = Vec::new();
        if let Some(sender) = sender {
            let _ = emit(sender, started).await;
        } else {
            events.push(started);
        }
        let result = self.compact_core(key).await;
        match result {
            Ok(compaction) => {
                events.push(ServerEvent::new(
                    request_id,
                    Some(key.clone()),
                    ServerEventKind::CompactionFinished(norte_code_wire::CompactionFinishedEvent {
                        compacted: true,
                        norte_session: Some(compaction.fresh.to_string()),
                        summary: Some(compaction.summary),
                        error: None,
                    }),
                ));
                // Compaction changes the active history immediately. Publish
                // its stats now so attached clients do not keep the old
                // context gauge until the next model request.
                let (_, spec, _) = self.require_record(key)?;
                if let Some(spec) = spec
                    && let Some(stats) = self.resume_stats(request_id, key, &spec)
                {
                    events.push(stats);
                }
            }
            Err(error) => {
                events.push(ServerEvent::new(
                    request_id,
                    Some(key.clone()),
                    ServerEventKind::CompactionFinished(norte_code_wire::CompactionFinishedEvent {
                        compacted: false,
                        norte_session: None,
                        summary: None,
                        error: Some(error.to_string()),
                    }),
                ));
            }
        }
        Ok(events)
    }

    fn begin_compaction(&self, key: &SessionKey) -> bool {
        let mut sessions = self.lock_sessions();
        let Some(record) = sessions.get_mut(key) else {
            return false;
        };
        if record.live.compacting {
            return false;
        }
        record.live.compacting = true;
        true
    }

    fn end_compaction(&self, key: &SessionKey) {
        if let Some(record) = self.lock_sessions().get_mut(key) {
            record.live.compacting = false;
        }
    }
}

pub(super) struct CompactionGuard<'a> {
    service: &'a Service,
    key: &'a SessionKey,
}

impl<'a> CompactionGuard<'a> {
    pub(super) fn begin(service: &'a Service, key: &'a SessionKey) -> Option<Self> {
        service
            .begin_compaction(key)
            .then_some(Self { service, key })
    }
}

impl Drop for CompactionGuard<'_> {
    fn drop(&mut self) {
        self.service.end_compaction(self.key);
    }
}

impl Service {
    /// The client-facing manual compaction, as a stream of events.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub(super) async fn compact_event_stream(
        &self,
        request_id: u64,
        key: SessionKey,
    ) -> Result<super::EventStream, ServiceError> {
        self.require_record(&key)?;
        let events = self
            .perform_compaction(request_id, &key, "manual", None)
            .await?;
        Ok(Box::pin(futures_util::stream::iter(events)))
    }

    /// Pins for compaction, as a stream of events.
    ///
    /// The pins are persisted with the session's stats and the compaction
    /// keeps the pinned turns verbatim; the client-facing frame the host
    /// answers with is built there, so this answers with the session's
    /// history page as it stands.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub(super) async fn context_pin_event(
        &self,
        request_id: u64,
        key: SessionKey,
        turn_ids: Vec<String>,
        pinned: bool,
    ) -> Result<super::EventStream, ServiceError> {
        self.require_record(&key)?;
        self.pin_turns(&key, &turn_ids, pinned).await?;
        Ok(empty_history_page(request_id, key))
    }

    /// A rewind, as a stream of events.
    ///
    /// Rewinding is a host operation over the session's history: the service
    /// records no rewind of its own here, so this answers with the session's
    /// history page as it stands.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub(super) async fn rewind_event(
        &self,
        request_id: u64,
        key: SessionKey,
    ) -> Result<super::EventStream, ServiceError> {
        self.require_record(&key)?;
        Ok(empty_history_page(request_id, key))
    }

    /// One page of history, as a stream of events.
    ///
    /// The service answers history reads as `MessageReplayed` events; the
    /// host gathers those into a `HistoryPage`. Until the host maps them
    /// onto a wire page, this answers with an empty page.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub(super) async fn history_get_event(
        &self,
        request_id: u64,
        key: SessionKey,
    ) -> Result<super::EventStream, ServiceError> {
        self.require_record(&key)?;
        Ok(empty_history_page(request_id, key))
    }

    /// The algorithm: summarise with the old transcript as the prefix, then
    /// seed a fresh Norte session with the summary, the todo list and the last
    /// `keep_recent` messages. The old session is never modified.
    ///
    /// The summary comes back with the new session id: it is what the fresh
    /// session was seeded with, and it is the only record of what the history
    /// became, so a client that shows it is showing the replacement rather than
    /// guessing at it.
    #[allow(clippy::too_many_lines)]
    pub(super) async fn compact_core(&self, key: &SessionKey) -> Result<Compaction, ServiceError> {
        let cancellation = self
            .lock_cancels()
            .get(key)
            .map(|registration| registration.token.clone())
            .unwrap_or_default();
        let (old, spec, _) = self.require_record(key)?;
        let spec = spec.ok_or(ServiceError::NoModelConfigured)?;
        let engine = self.engine(&spec, Some(key))?;
        let state = engine.session(old).await?;
        if state.phase != crate::runtime::Phase::Idle {
            return Err(ServiceError::Compaction(
                "the Norte session is not idle; resolve the turn first".to_owned(),
            ));
        }
        let history = engine.history(old).await?;
        // The turns the user pinned stay verbatim through compaction: they
        // are moved out of the conversation the summarizer sees and seeded
        // into the fresh session untouched, after the summary. When the
        // graph and the history disagree on the conversation, nothing is
        // pinned rather than guessing at which message is which.
        let (boundaries, pinned) = {
            let sessions = self.lock_sessions();
            sessions.get(key).map_or_else(
                || (Vec::new(), Vec::new()),
                |record| {
                    (
                        record.durable.turn_boundaries.clone(),
                        record
                            .durable
                            .pinned_turn_ids
                            .iter()
                            .cloned()
                            .collect::<Vec<_>>(),
                    )
                },
            )
        };
        let pinned_turns: Vec<u64> = pinned
            .iter()
            .filter_map(|id| {
                id.strip_prefix("turn_")
                    .and_then(|number| number.parse().ok())
            })
            .collect();
        let pinned_indices: std::collections::HashSet<usize> = if pinned_turns.is_empty() {
            std::collections::HashSet::new()
        } else {
            let head = self
                .store
                .load(old)
                .await
                .ok()
                .and_then(|stored| stored.head);
            let chain = match head {
                Some(head) => self.store.ancestors(head).await.ok(),
                None => None,
            };
            chain
                .as_deref()
                .filter(|chain| chain.len() == history.len())
                .map(|chain| pinned_turn_indices(chain, &boundaries, &pinned_turns, old))
                .unwrap_or_default()
                .into_iter()
                .collect()
        };
        let pinned_messages: Vec<Message> = history
            .iter()
            .enumerate()
            .filter(|(index, message)| {
                pinned_indices.contains(index) && message.role != Role::System
            })
            .map(|(_, message)| message.clone())
            .collect();
        let conversation: Vec<Message> = history
            .iter()
            .enumerate()
            .filter(|(index, message)| {
                message.role != Role::System && !pinned_indices.contains(index)
            })
            .map(|(_, message)| message.clone())
            .collect();
        if conversation.is_empty() {
            return Err(ServiceError::Compaction(
                "there is no conversation to compact yet".to_owned(),
            ));
        }
        let summary_engine = self
            .engine_with_layers(&spec, Some(key), None, None)?
            .with_store(Arc::new(InMemoryStore::new()));
        let scratch = summary_engine.create().await?;
        let mut request_messages = history.clone();
        request_messages.push(Message::user(SUMMARY_PROMPT));
        summary_engine
            .append_history(scratch.id, request_messages)
            .await?;
        let reasoning = resolve_reasoning(
            self.session_reasoning(key).as_ref(),
            &self.config().reasoning.default,
            &spec.capabilities.reasoning,
        )?;
        let turn = summary_engine
            .turn(scratch.id)
            .reasoning(reasoning)
            .tools(std::iter::empty::<norte::ToolName>())
            .cancellation(cancellation.clone())
            .start();
        let outcome = turn.finish().await?;
        let message = outcome.message.ok_or_else(|| {
            ServiceError::Compaction("the summary request committed no message".to_owned())
        })?;
        self.record_summary_usage(key, scratch.id, state.turn, &message)
            .await?;
        if cancellation.is_cancelled()
            || message
                .origin
                .as_ref()
                .is_some_and(|origin| origin.status == MessageStatus::Interrupted)
        {
            return Err(ServiceError::Compaction(
                "the summary request was cancelled; the original session is unchanged".to_owned(),
            ));
        }
        let summary = message.text();
        if summary.trim().is_empty() {
            return Err(ServiceError::Compaction(
                "the model returned an empty summary".to_owned(),
            ));
        }
        let start = recent_start(&conversation, self.config().compaction.keep_recent);
        let recent = conversation[start..].to_vec();
        let fresh = engine.create().await?;
        let mut seed = vec![Message::system(self.system_prompt.clone())];
        seed.push(Message::user(format!(
            "Summary of the earlier conversation, produced by Norte Code. Treat it as \
             context, not as a new request:\n\n{summary}"
        )));
        let todos = self.todo.text(Some(old));
        if !todos.starts_with("(the task list is empty)") {
            seed.push(Message::user(format!("Current task list:\n{todos}")));
        }
        seed.extend(pinned_messages);
        seed.extend(recent);
        engine.append_history(fresh.id, seed).await?;
        let seeded_history = engine.history(fresh.id).await?;
        let seeded = seeded_history.len();
        let context_used = estimate_context(&seeded_history);
        // Seeding may have awaited storage after the summary was accepted. Do
        // not switch sessions if cancellation landed there; once switched, the
        // persistence below must finish rather than be cancelled halfway.
        if cancellation.is_cancelled() {
            return Err(ServiceError::Compaction(
                "the summary request was cancelled; the original session is unchanged".to_owned(),
            ));
        }
        {
            let mut sessions = self.lock_sessions();
            let record = sessions
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            record.durable.id = fresh.id;
            record.durable.compacted_from = Some(old);
            record.durable.accounting.billed = seeded;
            record.durable.compaction_baseline = seeded;
            record.durable.accounting.context_used = context_used;
        }
        // The session it now is has a new engine id, so the phase is settled
        // through the one method that persists it and tells the client: a
        // direct field write here left the event unsent.
        self.set_phase(key, norte_code_wire::Phase::Idle).await;
        {
            let mut sessions = self.lock_sessions();
            if let Some(record) = sessions.get_mut(key) {
                self.approval_rules.load_session(
                    record.id(),
                    &record.durable.denied_tools,
                    &record.durable.allowed_tools,
                );
            }
        }
        self.todo.carry(old, fresh.id);
        self.persist(key).await?;
        Ok(Compaction {
            fresh: fresh.id,
            summary,
        })
    }

    /// The cost the summary of a compaction reported.
    pub(super) async fn record_summary_usage(
        &self,
        key: &SessionKey,
        scratch: norte::SessionId,
        turn: u64,
        message: &Message,
    ) -> Result<(), ServiceError> {
        let Some(origin) = &message.origin else {
            return Ok(());
        };
        for record in self.telemetry_for(key, scratch) {
            self.record_request(key, &record).await;
        }
        let cost = reported_cost(&origin.usage);
        let index = {
            let mut sessions = self.lock_sessions();
            let record = sessions
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            record.durable.accounting.requests += 1;
            record.durable.accounting.cost += cost.unwrap_or(0.0);
            if cost.is_none() {
                record.durable.accounting.unpriced += 1;
            }
            record.durable.accounting.input_tokens += origin.usage.input_tokens.unwrap_or(0);
            record.durable.accounting.output_tokens += origin.usage.output_tokens.unwrap_or(0);
            // The summary request is a request like any other, so its prompt
            // cache counts with the session's. It was the one counter this path
            // did not carry, and the two paths that write the record have to
            // agree or the session's cache share depends on which ran last.
            record.durable.accounting.cache_read_tokens +=
                origin.usage.cache_read_tokens.unwrap_or(0);
            record.durable.accounting.cache_write_tokens +=
                origin.usage.cache_write_tokens.unwrap_or(0);
            record.durable.accounting.requests
        };
        let ledger = CostRecord {
            session: key.to_string(),
            turn,
            index,
            model: origin.model.to_string(),
            input_tokens: origin.usage.input_tokens,
            output_tokens: origin.usage.output_tokens,
            reasoning_tokens: origin.usage.reasoning_tokens,
            cache_read_tokens: origin.usage.cache_read_tokens,
            cache_write_tokens: origin.usage.cache_write_tokens,
            cost_usd: cost,
            recorded_at: chrono::Utc::now(),
        };
        self.directory.record_cost(&ledger).await?;
        self.persist(key).await?;
        Ok(())
    }
}

/// One empty history page, the answer of the operations whose result the host
/// builds itself.
fn empty_history_page(request_id: u64, key: SessionKey) -> super::EventStream {
    single(
        request_id,
        Some(key),
        ServerEventKind::HistoryPage(norte_code_wire::HistoryPage {
            items: Vec::new(),
            has_more: false,
        }),
    )
}

/// The instruction that turns the old transcript into a handoff summary.
pub(super) use norte_code_prompts::COMPACTION_SUMMARY as SUMMARY_PROMPT;

/// The marker the compaction layer puts on the error that stops a request.
/// What a compaction produced.
///
/// The summary is carried, not dropped: it is what the fresh session was seeded
/// with, so a client that shows it is showing what the history became.
#[derive(Clone, Debug)]
pub(super) struct Compaction {
    /// The fresh session, seeded with the summary.
    pub(super) fresh: norte::SessionId,
    /// The summary the model produced.
    pub(super) summary: String,
}

pub(super) const COMPACTION_SAFE_POINT: &str = "norte-code: compaction safe point";

/// The context a session currently occupies, in tokens.
///
/// The provider's last prompt count plus its answer is authoritative. Only when
/// no request reported usage do we fall back to a bytes/4 estimate.
pub(super) fn used_context(history: &[Message]) -> u64 {
    if let Some(used) = history
        .iter()
        .rev()
        .find_map(|message| message.origin.as_ref())
        .map(|origin| {
            origin.usage.input_tokens.unwrap_or(0) + origin.usage.output_tokens.unwrap_or(0)
        })
        .filter(|used| *used > 0)
    {
        return used;
    }
    estimate_context(history)
}

/// Estimates a history that has not yet been sent to the active model.
fn estimate_context(history: &[Message]) -> u64 {
    serde_json::to_vec(history).map_or(0, |bytes| bytes.len() as u64 / 4)
}

/// The positions in `chain` (root first) of the messages of the pinned turns.
///
/// Every boundary names the last message of its turn; the messages of a
/// pinned turn are everything after the previous boundary of the same
/// session, up to that turn's own boundary. A boundary from another session
/// (a compaction ancestor) is skipped, as is one whose head is not in the
/// chain.
fn pinned_turn_indices(
    chain: &[norte::NodeId],
    boundaries: &[super::session_record::TurnBoundary],
    pinned: &[u64],
    session: norte::SessionId,
) -> Vec<usize> {
    let mut marks: Vec<(usize, u64)> = boundaries
        .iter()
        .filter(|boundary| boundary.session == session)
        .filter_map(|boundary| {
            let head = boundary.head?;
            chain
                .iter()
                .position(|id| *id == head)
                .map(|position| (position, boundary.turn))
        })
        .collect();
    marks.sort_by_key(|(position, _)| *position);
    let mut indices = Vec::new();
    let mut start = 0_usize;
    for (end, turn) in marks {
        if pinned.contains(&turn) {
            indices.extend(start..=end);
        }
        start = end + 1;
    }
    indices
}

/// Where a verbatim suffix may start without orphaning tool results.
pub(super) fn recent_start(messages: &[Message], keep: usize) -> usize {
    let mut start = messages.len().saturating_sub(keep);
    while start > 0
        && messages
            .get(start)
            .is_some_and(|message| message.role == Role::Tool)
    {
        start -= 1;
    }
    start
}

/// Whether the next request is over the compaction threshold.
///
/// The service updates it from the provider-reported usage as each request is
/// settled; the layer reads it just before the next request. It is shared by
/// every engine built for the turn and dropped after an eager compaction.
pub(super) struct CompactionGate {
    max_context: u64,
    threshold: f64,
    keep_recent: usize,
    due: AtomicBool,
}

impl CompactionGate {
    pub(super) fn new(max_context: u64, threshold: f64, keep_recent: usize) -> Self {
        Self {
            max_context,
            threshold,
            keep_recent,
            due: AtomicBool::new(false),
        }
    }

    #[allow(clippy::cast_precision_loss)]
    pub(super) fn update(&self, used: u64) {
        let due = used as f64 >= self.max_context as f64 * self.threshold;
        self.due.store(due, Ordering::Relaxed);
    }

    pub(super) fn due(&self) -> bool {
        self.due.load(Ordering::Relaxed)
    }
}

/// Aborts a model request at a safe point instead of sending it, so the
/// service can compact the idle session and restart the turn on the new one.
pub(super) struct CompactionLayer {
    pub(super) gate: Arc<CompactionGate>,
}

#[async_trait]
impl Layer for CompactionLayer {
    fn name(&self) -> &'static str {
        "compaction"
    }

    async fn wrap(
        &self,
        context: &LayerContext,
        request: ModelRequest,
        next: &dyn Continuation,
    ) -> norte::Result<ModelStream> {
        if self.gate.due() && request.messages.len() > self.gate.keep_recent.saturating_add(1) {
            let detail = format!(
                "used context reached the {} threshold of the model window; \
                 compacting before the next request",
                self.gate.threshold
            );
            // The layer names the refusal; the harness puts it in the audit
            // trail as `LayerShortCircuited` before propagating this.
            return Err(norte::Error::ShortCircuited {
                layer: self.name().to_owned(),
                reason: ShortCircuitReason::Custom {
                    name: "compaction_due".to_owned(),
                    detail: format!("{COMPACTION_SAFE_POINT}: {detail}"),
                },
            });
        }
        next.call(context, request).await
    }
}

/// Whether an engine error is the compaction layer stopping before a request.
pub(super) fn is_compaction_abort(event: &EngineEvent) -> bool {
    matches!(
        event,
        EngineEvent::Error { message, .. } if is_compaction_message(message)
    )
}

pub(super) fn is_compaction_message(message: &str) -> bool {
    message.contains(COMPACTION_SAFE_POINT)
}

#[cfg(test)]
#[path = "../../tests/unit/service/compaction.rs"]
mod tests;
