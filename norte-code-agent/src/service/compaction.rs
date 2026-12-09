//! Compaction trigger, layer and history helpers.
//!
//! A compaction rewrites a long transcript as a handoff summary and seeds a
//! fresh Norte session with it, so the context keeps fitting the window.

use std::sync::Arc;

use norte::Message;
use norte::MessageStatus;
use norte::Role;
use norte_code_store_memory::InMemoryStore;
use norte_code_wire::{CompactionReason, ServerEvent, ServerEventKind, SessionKey};

use super::compaction_mechanism::{estimate_context, recent_start, used_context};
use super::mapping::{emit, reported_cost, single};
use super::models::resolve_reasoning;
use super::{CostRecord, ModelSpec, Service, ServiceError};

mod binding;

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
        let settings = self.profile_for_session(key)?.compaction;
        if !settings.enabled {
            return Ok(false);
        }
        if self
            .sessions
            .read(key, |record| record.live.compacting)
            .unwrap_or(true)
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
        let baseline = self.sessions.inspect(|records| {
            records
                .get(key)
                .map_or(0, |record| record.durable.compaction_baseline)
        });
        if history.len() <= baseline || history.len() <= settings.keep_recent.saturating_add(1) {
            return Ok(false);
        }
        let used = used_context(&history);
        Ok(used as f64 >= max_context as f64 * settings.threshold)
    }

    /// Runs one compaction and reports its events, including a failure.
    ///
    /// With a sender, the start is emitted before the work and omitted from the
    /// returned events. Without one, both events are returned for manual replay.
    pub(super) async fn perform_compaction(
        &self,
        request_id: u64,
        key: &SessionKey,
        reason: CompactionReason,
        sender: Option<&tokio::sync::mpsc::Sender<ServerEvent>>,
    ) -> Result<Vec<ServerEvent>, ServiceError> {
        let _guard = CompactionGuard::begin(self, key).ok_or_else(|| {
            ServiceError::Compaction("another compaction is already running".to_owned())
        })?;
        let started = ServerEvent::new(
            request_id,
            Some(key.clone()),
            ServerEventKind::CompactionStarted(norte_code_wire::CompactionStarted { reason }),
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
        self.sessions
            .edit(key, |record| {
                if record.live.compacting {
                    return false;
                }
                record.live.compacting = true;
                true
            })
            .unwrap_or(false)
    }

    fn end_compaction(&self, key: &SessionKey) {
        self.sessions.edit(key, |record| {
            record.live.compacting = false;
        });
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
        let _owner = self.turns.try_admit(&key)?;
        let deadline = self.turns.deadline();
        let events = tokio::select! {
            biased;
            () = deadline.cancelled() => return Err(ServiceError::TurnGateClosed),
            result = self.perform_compaction(request_id, &key, CompactionReason::Manual, None) => result?,
        };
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
        let settings = self.profile_for_session(key)?;
        let cancellation = self
            .turns
            .cancellation(key)
            .ok_or(ServiceError::TurnGateClosed)?;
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
            self.sessions.inspect(|sessions| {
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
            })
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
            &settings.reasoning.default,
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
        let start = recent_start(&conversation, settings.compaction.keep_recent);
        let recent = conversation.get(start..).unwrap_or_default().to_vec();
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
        self.commit_compaction(key, old, fresh.id, seeded, context_used)
            .await?;
        {
            self.sessions.read(key, |record| {
                self.approval_rules.load_session(
                    record.id(),
                    &record.durable.denied_tools,
                    &record.durable.allowed_tools,
                );
            });
        }
        self.todo.carry(old, fresh.id);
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
            self.sessions.require_mut(key, |record| {
                record.durable.accounting.requests =
                    record.durable.accounting.requests.saturating_add(1);
                record.durable.accounting.cost += cost.unwrap_or(0.0);
                if cost.is_none() {
                    record.durable.accounting.unpriced =
                        record.durable.accounting.unpriced.saturating_add(1);
                }
                record.durable.accounting.input_tokens = record
                    .durable
                    .accounting
                    .input_tokens
                    .saturating_add(origin.usage.input_tokens.unwrap_or(0));
                record.durable.accounting.output_tokens = record
                    .durable
                    .accounting
                    .output_tokens
                    .saturating_add(origin.usage.output_tokens.unwrap_or(0));
                // The summary request is a request like any other, so its prompt
                // cache counts with the session's. It was the one counter this path
                // did not carry, and the two paths that write the record have to
                // agree or the session's cache share depends on which ran last.
                record.durable.accounting.cache_read_tokens = record
                    .durable
                    .accounting
                    .cache_read_tokens
                    .saturating_add(origin.usage.cache_read_tokens.unwrap_or(0));
                record.durable.accounting.cache_write_tokens = record
                    .durable
                    .accounting
                    .cache_write_tokens
                    .saturating_add(origin.usage.cache_write_tokens.unwrap_or(0));
                record.durable.accounting.requests
            })?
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
        self.ledger.record_cost(&ledger).await?;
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
        start = end.saturating_add(1);
    }
    indices
}

#[cfg(test)]
#[path = "../../tests/unit/service/compaction.rs"]
mod tests;
