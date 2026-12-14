//! Starting a turn: its boundary and its replay.

use super::{
    Started, TurnRequest, context::TurnOutput, input::ReservedInput, media::unsupported_attachment,
    run::EnginePlan,
};
use crate::service::{
    Service, ServiceError, mapping::to_phase, terminal_boundary::TerminalIntent,
    turn_coordinator::Admission,
};
use norte_code_wire::{ErrorCode, ServerEvent, ServerEventKind, SessionKey};
use std::{borrow::Cow, sync::Arc};

impl Service {
    #[allow(clippy::too_many_lines)]
    pub(super) async fn prepare_turn(
        self: &Arc<Self>,
        key: SessionKey,
        admission: Arc<Admission>,
        request: TurnRequest,
        reserved: Option<ReservedInput>,
    ) -> Result<Started, ServiceError> {
        let TurnRequest {
            origin,
            input,
            attachments,
            reasoning,
            replay,
        } = request;
        let request_id = origin.request;
        if reserved.is_none() {
            if self.sessions.read(&key, |r| r.live.fixed_text) == Some(true) {
                self.check_fixed_ports(
                    Some(&key),
                    &self.profile_for_session(&key)?,
                    replay || !attachments.is_empty(),
                )?;
            }
            self.recover_pending_terminal(&key).await?;
        } else if replay || !attachments.is_empty() || reasoning.is_some() || input.is_none() {
            return Err(ServiceError::TurnGateClosed);
        }
        let scope = reserved.as_ref().and_then(ReservedInput::stationary);
        let (mut nid, mut spec) = if let Some(scope) = &scope {
            let (nid, route) = scope.reference()?;
            (nid, Cow::Borrowed(route))
        } else {
            let (nid, _, _) = self.require_record(&key)?;
            let spec = self
                .effective_spec_at(&key, &self.configuration.active())?
                .filter(|spec| !spec.model.trim().is_empty())
                .ok_or_else(|| self.missing_model_error_for_session(&key))?;
            (nid, Cow::Owned(spec))
        };
        let cancellation = admission.cancellation();
        // A reserved input records the interaction with its accepted intent.
        if reserved.is_none() {
            self.touch_session(&key).await?;
        }
        let mut leading = Vec::new();
        if reserved.is_none()
            && let Some(changed) = self.apply_pending_model(request_id, &key).await?
        {
            leading.push(changed);
            let (new_nid, new_spec, _) = self.require_record(&key)?;
            let new_spec = new_spec.ok_or_else(|| self.missing_model_error_for_session(&key))?;
            nid = new_nid;
            spec = Cow::Owned(new_spec);
        }
        if reserved.is_none() && self.compaction_due(&key, &spec, nid).await? {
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
            spec = Cow::Owned(new_spec);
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
        // A queued override may arrive between reservation and preflight.
        // Never consume it on behalf of a reserved input.
        if reserved.is_some() && (pending_reasoning.is_some() || !pending_steers.is_empty()) {
            return Err(ServiceError::TurnGateClosed);
        }
        // Precedence: an explicit message setting, then a one-shot override,
        // then the session override, then the configured default.
        let requested_reasoning = reasoning
            .or(pending_reasoning.clone())
            .or(session_reasoning);
        let session_config = self.profile_for_session(&key)?;
        let (engine, gate, state) = if let Some(scope) = &scope {
            // No graph repair, queued mutation or engine construction on this
            // path. The pending intent is revalidated under the directory writer.
            (
                EnginePlan::Submitted(Arc::clone(scope)),
                None,
                self.store.load(nid).await?,
            )
        } else {
            let gate = self.compaction_gate(&spec, &session_config);
            let engine = self.live_engine(&key, gate.clone(), requested_reasoning.clone(), None)?;
            let state = engine.session(nid).await?;
            (EnginePlan::Local(Box::new(engine)), gate, state)
        };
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
        let intent = if let Some(reserved) = reserved {
            if !to_phase(state.phase).is_idle() || cancellation.is_cancelled() {
                return Err(ServiceError::TurnGateClosed);
            }
            TerminalIntent::Submitted(Box::new(reserved))
        } else {
            TerminalIntent::Local(origin.name)
        };
        let execution = self.begin_terminal_turn(&key, turn, intent).await?;
        // Only the stationary engine requires the execution as an opening
        // proof. Managed roots keep the receipt and use the ordinary engine.
        let opening = execution.filter(|_| scope.is_some());
        if let Some(window) = &origin.window {
            admission.observe(Arc::clone(window));
        }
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
            return Ok(Started {
                receipt,
                events: Box::pin(futures_util::stream::iter(rejected)),
                execution,
            });
        }
        // Publish the start before replaying the transcript; the runner emits later.
        leading.push(started);
        leading.extend(replay);
        let (tx, events) = TurnOutput::open(origin.window, leading);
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
                    opening,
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

        Ok(Started {
            receipt,
            events,
            execution,
        })
    }
}
