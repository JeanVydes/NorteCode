//! Starting a turn: its boundary and its replay.

use futures_util::StreamExt;
use std::sync::Arc;
use tokio::sync::mpsc;

use norte_code_wire::{
    Attachment, ErrorCode, Reasoning as ProtocolReasoning, ServerEvent, ServerEventKind, SessionKey,
};

use crate::service::mapping::to_phase;
use crate::service::turn_coordinator::TurnReceipt;
use crate::service::{EventStream, Service, ServiceError};

use super::media::unsupported_attachment;

impl Service {
    /// The outer option distinguishes a new message (which replaces the
    /// message budget) from a resume (which keeps the one already in force).
    pub(crate) async fn start_turn(
        self: &Arc<Self>,
        origin: impl Into<crate::service::turn_names::TurnOrigin>,
        session: Option<SessionKey>,
        input: Option<String>,
        attachments: Vec<Attachment>,
        reasoning: Option<ProtocolReasoning>,
        replay: bool,
    ) -> Result<EventStream, ServiceError> {
        let origin = origin.into();
        let (_, events) = self
            .admit_turn(origin, session, input, attachments, reasoning, replay)
            .await?;
        Ok(events)
    }

    /// An already-consumed job report yields an empty stream and no admission.
    pub(in crate::service) async fn admit_turn(
        self: &Arc<Self>,
        origin: crate::service::turn_names::TurnOrigin,
        session: Option<SessionKey>,
        input: Option<String>,
        attachments: Vec<Attachment>,
        reasoning: Option<ProtocolReasoning>,
        replay: bool,
    ) -> Result<(Option<TurnReceipt>, EventStream), ServiceError> {
        let deadline = self.turns.deadline();
        tokio::select! {
            biased;
            () = deadline.cancelled() => Err(ServiceError::TurnGateClosed),
            stream = self.prepare_turn(origin, session, input, attachments, reasoning, replay) => stream,
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn prepare_turn(
        self: &Arc<Self>,
        origin: crate::service::turn_names::TurnOrigin,
        session: Option<SessionKey>,
        input: Option<String>,
        attachments: Vec<Attachment>,
        reasoning: Option<ProtocolReasoning>,
        replay: bool,
    ) -> Result<(Option<TurnReceipt>, EventStream), ServiceError> {
        let request_id = origin.request;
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
        if !origin.needed(self, &key) {
            return Ok((None, Box::pin(futures_util::stream::empty())));
        }
        if self.sessions.read(&key, |r| r.live.fixed_text) == Some(true) {
            self.check_fixed_ports(
                Some(&key),
                &self.profile_for_session(&key)?,
                replay || !attachments.is_empty(),
            )?;
        }
        self.recover_pending_terminal(&key).await?;
        let (mut nid, _, _) = self.require_record(&key)?;
        let mut spec = self
            .effective_spec_at(&key, &self.configuration.active())?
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
        let gate = self.compaction_gate(&spec, &session_config);
        let engine = self.live_engine(&key, gate.clone(), requested_reasoning.clone())?;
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
        // A resumed client may request history alongside a new message.
        let replay = if replay {
            let mut events = Vec::new();
            if let Some(stats) = self.resume_stats(request_id, &key, &spec) {
                events.push(stats);
            }
            events.extend(self.recent_replay_events(request_id, &key).await);
            events
        } else {
            Vec::new()
        };
        // Refuse unsupported input before committing it; otherwise every later
        // request would replay a part the model cannot consume.
        self.begin_terminal_turn(&key, turn, origin.name).await?;
        let receipt = admission.start(turn);
        let started = ServerEvent::new(
            request_id,
            Some(key.clone()),
            ServerEventKind::TurnStarted(norte_code_wire::TurnStarted { turn }),
        );
        if let Some((code, message)) = unsupported_attachment(&spec.capabilities, &attachments) {
            // A session parked on an approval must keep its own phase.
            let phase = to_phase(state.phase);
            let publication = self
                .turns
                .publish(&key, turn)
                .ok_or(ServiceError::TurnGateClosed)?;
            let (failure, terminal) = self
                .checkpoint_report(
                    request_id,
                    &key,
                    &publication,
                    norte_code_wire::TurnFinished {
                        policy_stop: None,
                        error: Some(code),
                        cancelled: false,
                        turn,
                        phase,
                        committed: false,
                        output_schema_valid: None,
                    },
                )
                .await;
            let mut rejected = vec![
                started,
                ServerEvent::error(request_id, Some(key), code, message),
            ];
            rejected.extend(failure);
            rejected.push(terminal);
            return Ok((
                Some(receipt),
                Box::pin(futures_util::stream::iter(rejected)),
            ));
        }
        // Publish the start before replaying the transcript; the runner emits later.
        leading.push(started);
        leading.extend(replay);
        let (tx, rx) = mpsc::channel::<ServerEvent>(256);
        let task_cancellation = cancellation;

        let this = Arc::clone(self);
        let task_key = key.clone();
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
                    requested_reasoning,
                    &session_config.retry,
                    &tx,
                    &task_cancellation,
                )
                .await;
            let failure_code = result.as_ref().err().map(super::finish::runner_error_code);
            if let (Err(error), Some(code)) = (&result, failure_code) {
                let _ = tx
                    .send(ServerEvent::error(
                        request_id,
                        Some(task_key.clone()),
                        code,
                        error.to_string(),
                    ))
                    .await;
            }
            // An early error or detached receiver can end the runner before
            // its normal epilogue. Only the outstanding owner may publish.
            if let Some(publication) = this.turns.publish(&task_key, turn) {
                this.publish_terminal(
                    request_id,
                    &task_key,
                    &tx,
                    publication,
                    norte_code_wire::TurnFinished {
                        policy_stop: None,
                        error: failure_code,
                        cancelled: false,
                        turn,
                        phase: norte_code_wire::Phase::Idle,
                        committed: false,
                        output_schema_valid: None,
                    },
                )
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

        let events = futures_util::stream::iter(leading)
            .chain(futures_util::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            }));
        Ok((Some(receipt), Box::pin(events)))
    }
}
