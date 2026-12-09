//! Starting a turn: its boundary and its replay.

use std::sync::Arc;

use futures_util::StreamExt;

use tokio::sync::mpsc;

use norte_code_wire::{
    Attachment, ErrorCode, Reasoning as ProtocolReasoning, ServerEvent, ServerEventKind, SessionKey,
};

use crate::service::mapping::to_phase;
use crate::service::models::resolve_reasoning;
use crate::service::{EventStream, Service, ServiceError};

use super::history::{compaction_ancestors, replay_events, restored_todos};
use super::media::unsupported_attachment;

impl Service {
    /// The outer option distinguishes a new message (which replaces the
    /// message budget) from a resume (which keeps the one already in force).
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(crate) async fn start_turn(
        self: &Arc<Self>,
        request_id: u64,
        session: Option<SessionKey>,
        input: Option<String>,
        attachments: Vec<Attachment>,
        reasoning: Option<ProtocolReasoning>,
        replay: bool,
    ) -> Result<EventStream, ServiceError> {
        let deadline = self.turns.deadline();
        tokio::select! {
            biased;
            () = deadline.cancelled() => Err(ServiceError::TurnGateClosed),
            stream = self.prepare_turn(request_id, session, input, attachments, reasoning, replay) => stream,
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn prepare_turn(
        self: &Arc<Self>,
        request_id: u64,
        session: Option<SessionKey>,
        input: Option<String>,
        attachments: Vec<Attachment>,
        reasoning: Option<ProtocolReasoning>,
        replay: bool,
    ) -> Result<EventStream, ServiceError> {
        let key = match session {
            Some(key) => {
                self.require_record(&key)?;
                key
            }
            None => self.create_session(None).await?,
        };
        // Waiting may span a compaction or a model change. Only the owner may
        // resolve the conversation and model used for the next execution.
        let admission = self.turns.admit(&key).await?;
        let (mut nid, spec, _) = self.require_record(&key)?;
        let mut spec = spec
            .filter(|spec| !spec.model.trim().is_empty())
            .ok_or_else(|| self.missing_model_error_for_session(&key))?;
        let cancellation = admission.cancellation();
        self.touch_session(&key).await?;
        let mut leading = Vec::new();
        if let Some(changed) = self.apply_pending_model(request_id, &key).await? {
            leading.push(changed);
            let (new_nid, new_spec, _) = self.require_record(&key)?;
            let new_spec = new_spec.ok_or_else(|| self.missing_model_error_for_session(&key))?;
            nid = new_nid;
            spec = new_spec;
        }
        if self.compaction_due(&key, &spec, nid).await? {
            // The compaction joins what the boundary already reported: a model
            // switch that landed first must not be dropped.
            let events = match self
                .perform_compaction(
                    request_id,
                    &key,
                    norte_code_wire::CompactionReason::Threshold,
                    None,
                )
                .await
            {
                Ok(events) => events,
                Err(error) => vec![ServerEvent::error(
                    request_id,
                    Some(key.clone()),
                    ErrorCode::Conflict,
                    error.to_string(),
                )],
            };
            leading.extend(events);
            let (new_nid, new_spec, _) = self.require_record(&key)?;
            let new_spec = new_spec.ok_or_else(|| self.missing_model_error_for_session(&key))?;
            nid = new_nid;
            spec = new_spec;
        }
        let (session_reasoning, pending_reasoning, pending_steers) = {
            self.sessions
                .read(&key, |record| {
                    (
                        record.durable.reasoning.clone(),
                        record.durable.pending_reasoning.clone(),
                        record.live.pending_steers.clone(),
                    )
                })
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?
        };
        // Precedence: an explicit message setting, then a one-shot override,
        // then the session override, then the configured default.
        let requested_reasoning = reasoning
            .or(pending_reasoning.clone())
            .or(session_reasoning);
        let session_config = self.profile_for_session(&key)?;
        let reasoning = resolve_reasoning(
            requested_reasoning.as_ref(),
            &session_config.reasoning.default,
            &spec.capabilities.reasoning,
        )?;
        let gate = Self::compaction_gate(&spec, &session_config);
        let engine = self.engine_with_layers(&spec, Some(&key), gate.clone(), None)?;
        let state = engine.session(nid).await?;
        let last_turn = self
            .sessions
            .inspect(|records| records.get(&key).map_or(0, |record| record.live.last_turn));
        let turn = state.turn.max(last_turn).checked_add(1).ok_or_else(|| {
            ServiceError::Norte(norte::Error::InvalidInput(
                "session turn numbers exhausted".to_owned(),
            ))
        })?;
        // The steering messages belong to the turn boundary that is starting
        // now. The interceptor takes them before the turn's input, so they keep
        // their arrival order; a message the engine already holds is not
        // queued twice.
        for steered in &pending_steers {
            if !self.steering.is_pending(nid, &steered.id) {
                self.steering.push(nid, steered.clone());
            }
        }
        if pending_reasoning.is_some() {
            self.clear_pending(&key, pending_reasoning.as_ref(), &[]);
            self.persist(&key).await?;
        }
        // A client that starts blank cannot tell what the session holds, so it
        // asks for the transcript. It asks explicitly because the request's own
        // shape cannot answer it: a resume has no message and a message has one,
        // but `run --session KEY` sends a message to a session with a history
        // and wants both.
        let replay = if replay {
            let ancestors = compaction_ancestors(self.directory.as_ref(), nid).await;
            let mut events = Vec::new();
            if let Some(stats) = self.resume_stats(request_id, &key, &spec) {
                events.push(stats);
            }
            events.extend(replay_events(request_id, &key, &engine, nid, &ancestors).await);
            // The task list is the model's, written through `todo`, and it lives
            // in the call it made: which is committed with the conversation and
            // therefore survived the restart. Reading it back puts the widget on
            // screen and, just as much, gives the next compaction a list to
            // summarise instead of nothing.
            if let Ok(history) = engine.history(nid).await {
                let todos = restored_todos(&history);
                if !todos.is_empty() {
                    self.todo.restore(nid, todos.clone());
                    events.push(ServerEvent::new(
                        request_id,
                        Some(key.clone()),
                        ServerEventKind::SessionTodos(norte_code_wire::SessionTodosEvent { todos }),
                    ));
                }
            }
            events
        } else {
            Vec::new()
        };
        // A turn starts by committing the user's message and only then checks
        // it against the model, so an attachment the model cannot take used to
        // be committed first and rejected second: every later turn rebuilt the
        // history, met the same part and failed the same way, which left the
        // session unusable. A new model did not help, because the part is in the
        // history, not in the request. The check therefore belongs here, before
        // anything is committed: a part that cannot be sent is refused while
        // there is still nothing to undo, and the session carries on.
        if let Some((code, message)) = unsupported_attachment(&spec.capabilities, &attachments) {
            // The session's own phase, not a made-up `Idle`: nothing was
            // committed, so whatever it was before the turn it still is, and a
            // session parked on an approval has to stay parked for the client
            // that is looking at the approval it owes.
            let phase = to_phase(state.phase);
            self.set_phase(&key, phase).await;
            let stream: EventStream = Box::pin(futures_util::stream::iter(vec![
                ServerEvent::new(
                    request_id,
                    Some(key.clone()),
                    ServerEventKind::TurnStarted(norte_code_wire::TurnStarted { turn }),
                ),
                ServerEvent::error(request_id, Some(key.clone()), code, message),
                ServerEvent::new(
                    request_id,
                    Some(key.clone()),
                    ServerEventKind::TurnFinished(norte_code_wire::TurnFinished {
                        cancelled: cancellation.is_cancelled(),
                        turn,
                        phase,
                        committed: false,
                        output_schema_valid: None,
                    }),
                ),
            ]));
            return Ok(stream);
        }
        // The turn starts here, in the stream's prefix, so a client always sees
        // it begin before the transcript it replays. `run_turn` used to be the
        // only sender, and its event arrives after this prefix is read, which
        // put `TurnStarted` after the replayed messages.
        leading.push(ServerEvent::new(
            request_id,
            Some(key.clone()),
            ServerEventKind::TurnStarted(norte_code_wire::TurnStarted { turn }),
        ));
        leading.extend(replay);
        let (tx, rx) = mpsc::channel::<ServerEvent>(256);
        let task_cancellation = cancellation;

        let this = Arc::clone(self);
        let task_key = key.clone();
        admission.start(turn);
        let deadline = self.turns.deadline();
        let run = async move {
            let _admission = admission;
            let runner = Arc::clone(&this);
            let result = runner
                .run_turn(
                    engine,
                    gate,
                    request_id,
                    &task_key,
                    nid,
                    turn,
                    input,
                    attachments,
                    reasoning,
                    spec.capabilities.max_output,
                    &session_config.retry,
                    &tx,
                    &task_cancellation,
                )
                .await;
            if let Err(error) = result {
                let _ = tx
                    .send(ServerEvent::error(
                        request_id,
                        Some(task_key.clone()),
                        ErrorCode::Internal,
                        error.to_string(),
                    ))
                    .await;
            }
            // An early error or detached receiver can end the runner before
            // its normal epilogue. Only the outstanding owner may publish.
            if let Some(publication) = this.turns.publish(&task_key, turn) {
                this.set_phase(&task_key, norte_code_wire::Phase::Idle)
                    .await;
                let _ = tx
                    .send(ServerEvent::new(
                        request_id,
                        Some(task_key),
                        ServerEventKind::TurnFinished(norte_code_wire::TurnFinished {
                            cancelled: publication.cancelled,
                            turn,
                            phase: norte_code_wire::Phase::Idle,
                            committed: false,
                            output_schema_valid: None,
                        }),
                    ))
                    .await;
            }
        };
        tokio::spawn(async move {
            tokio::select! {
                biased;
                () = deadline.cancelled() => {},
                () = run => {},
            }
        });

        Ok(Box::pin(futures_util::stream::iter(leading).chain(
            futures_util::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            }),
        )))
    }
}
