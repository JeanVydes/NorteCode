//! Attaching a connection to a session, as `impl NorteCodeRaepHost` blocks.

use norte_code_wire::SessionKey;
use raep_types::{AttachMode, Envelope, SessionAttach, StandardFrameType};
use serde_json::Value;

#[allow(clippy::wildcard_imports)]
#[allow(unused_imports)]
use super::*;
use capabilities::{negotiated_capabilities, session_agent_summary};
use payloads::{SessionStatePayload, SessionStateStatus, truncate_preview};

use super::NorteCodeRaepHost;

impl NorteCodeRaepHost {
    /// Attaches a connection to a session and returns the frames it must
    /// replay first.
    ///
    /// # Errors
    ///
    /// Returns an error when the payload is not a valid attach, when the mode
    /// is refused for this session, or when the replay file cannot be read.
    #[allow(clippy::too_many_lines)]
    pub(crate) async fn attach(
        &self,
        frame: Envelope<Value>,
        lifetime: super::attachments::AttachmentLifetime,
        binding: Option<super::live_delivery::StreamBinding<'_>>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let client_id = super::client_id_from_frame(&frame);
        let attach: SessionAttach = serde_json::from_value(frame.payload)?;
        let client_capabilities = attach.capabilities.clone().unwrap_or_default();
        let job_turn_policy = parse_job_turn_policy(attach.options.as_ref())?;
        let mode = attach.mode.unwrap_or(AttachMode::Controller);
        if mode == AttachMode::Observer
            && (job_turn_policy.is_some() || attach.agent_override.is_some())
        {
            return Err(HostError::InvalidFrame(
                "FORBIDDEN: observer attachments cannot configure agent settings or job_turn_policy".to_owned(),
            ));
        }
        let agent_id = if attach.agent_id.is_empty() {
            self.config.agent_id.clone()
        } else {
            attach.agent_id.clone()
        };
        let service = if frame.session_id.is_empty() {
            self.service_for_agent(&agent_id)?
        } else {
            self.service_for_session(&frame.session_id)?
        };
        let (session_id, created) = if frame.session_id.is_empty() {
            let key = service
                .start_session_for(agent_id.clone(), None)
                .await
                .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
            (key.to_string(), true)
        } else {
            (frame.session_id.clone(), false)
        };
        let exists = created
            || service
                .stored_agent_profile(&SessionKey::new(&session_id))
                .is_some();
        // A session this host cannot find is not created here, whatever
        // `create_if_missing` says: the id was chosen by the client, and
        // binding a fresh engine session to it would resurrect a deleted
        // session — and fail later with a store error naming an internal id.
        // A new session is made by attaching with an empty id, or by POSTing
        // one; reusing an id that is gone is "not found".
        if !exists {
            return Err(HostError::SessionNotFound);
        }
        // `agent_mismatch` (RFC 6): for an existing session, the requested
        // agent must equal the session's current agent.
        if !created {
            let current_agent = self.agent_for_session(&session_id);
            if current_agent != agent_id {
                return Err(HostError::InvalidFrame(format!(
                    "agent_mismatch: session runs agent `{current_agent}`"
                )));
            }
        }
        // Bind before replay or attachment emission, even when the host allocated the id.
        let live = match binding {
            Some(super::live_delivery::StreamBinding::Attach(slot)) => {
                Some(slot.insert(self.events.scoped(&session_id)))
            }
            _ => None,
        };
        let attachment = super::attachments::Attachment {
            id: frame.id.clone(),
            client_id: client_id.clone(),
            mode: mode.clone(),
            capabilities: client_capabilities.clone(),
            lifetime,
        };
        let reservation = self
            .leases
            .reserve(&session_id, &attachment, attach.takeover)?;
        {
            service
                .touch_session(&SessionKey::new(session_id.clone()))
                .await
                .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
            // A ghost record (its stored session is gone) would fail this attach
            // later with an id nobody sent; it is cleared here, where a client is
            // opening the session, and not on every list refresh.
            service.prune_orphaned_sessions().await;
            // `agent_override` on attach (RFC 6/7): same fragment as in
            // `SESSION_CONFIGURE`. Applied through the same translation, after
            // the session is bound but before `SESSION_ATTACHED` is emitted.
            let override_frames = match attach.agent_override.as_ref() {
                Some(value) => {
                    let value: norte_code_wire::overrides::AgentOverride =
                        serde_json::from_value(value.clone())?;
                    self.apply_agent_override(&session_id, &value).await?
                }
                None => Vec::new(),
            };
            let resumed = self.replay_last_seq(&session_id).await?.unwrap_or(0);
            {
                let mut state = self.state.lock().await;
                if !state.sequences.contains_key(&session_id) {
                    state.sequences.insert(session_id.clone(), resumed);
                }
            }
            let (replayed, replay_meta) = match attach.resume_from_seq {
                Some(after) => {
                    let window = self.replay_after(&session_id, after).await?;
                    (
                        window
                            .frames
                            .into_iter()
                            .map(|frame| frame.envelope)
                            .collect(),
                        window.meta,
                    )
                }
                None => (Vec::new(), norte_code_wire::ReplayMeta::default()),
            };
            if let Some(live) = live {
                live.record_replay(&replayed);
            }
            let last_seq = self.current_seq(&session_id).await;
            let session_key = SessionKey::new(session_id.clone());
            let active_turn = {
                let book = &self.state.lock().await.turns;
                let running = service
                    .session_active_turn_id(&session_key)
                    .and_then(|turn| service.public_turn_id(&session_key, turn));
                let active = running.is_some();
                running
                    .or_else(|| book.reserved(&session_id))
                    .map(|turn_id| norte_code_wire::ActiveTurnInfo {
                        turn_id: turn_id.to_string(),
                        // A session parked on a tool batch is still running it,
                        // not waiting for a person: there is no approval step.
                        phase: match service.session_phase(&session_key) {
                            norte_code_wire::Phase::AwaitingTool => {
                                norte_code_wire::ActiveTurnPhase::ExecutingTool
                            }
                            _ if active => norte_code_wire::ActiveTurnPhase::CallingProvider,
                            _ => norte_code_wire::ActiveTurnPhase::Accepted,
                        },
                    })
            };
            let attached = self
                .emit(
                    &session_id,
                    StandardFrameType::SessionAttached,
                    payload(norte_code_wire::SessionAttachedPayload {
                        created,
                        mode: mode.clone(),
                        client_id: client_id.clone(),
                        last_seq,
                        replay: replay_meta,
                        negotiated_capabilities: negotiated_capabilities(
                            self.uploads_enabled(),
                            &client_capabilities,
                        ),
                        agent: session_agent_summary(
                            &service,
                            // The agent that owns the session, not the host's
                            // default one: a session of another profile is
                            // served by its own service, and a client that reads
                            // this id back would address the wrong one.
                            &agent_id,
                            &self.config.server_version,
                            &SessionKey::new(session_id.clone()),
                            self.uploads_enabled(),
                        ),
                        active_turn,
                    }),
                )
                .await?;
            let imported_from = service.session_imported_from(&session_key);
            if mode == AttachMode::Controller {
                service
                    .activate_imported_session(&session_key)
                    .await
                    .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
                if let Some(policy) = job_turn_policy
                    && !service.set_job_turn_policy(&session_key, policy)
                {
                    return Err(HostError::SessionNotFound);
                }
            }
            let title = service.session_title(&SessionKey::new(session_id.clone()));
            let history_summary = service
                .transcript_preview(&session_key, 20)
                .await
                .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?
                .into_iter()
                .map(|item| truncate_preview(item, 2 * 1024))
                .collect();
            let state = self
                .emit(
                    &session_id,
                    StandardFrameType::SessionState,
                    payload(SessionStatePayload {
                        status: SessionStateStatus::Active,
                        title: title.as_deref(),
                        history_summary,
                        imported_from: imported_from.as_ref(),
                    }),
                )
                .await?;
            // The frames the client missed come first: the attach frame that
            // follows names the window it just replayed.
            let mut output = replayed;
            output.push(attached);
            output.push(state);
            output.extend(override_frames);
            if let Some(stats) = service.resume_session_stats(&session_key) {
                output.push(self.emit_event(&session_id, stats).await?);
            }
            for revoked_client_id in reservation.grant(attachment)? {
                self.emit_event(
                    &session_id,
                    norte_code_wire::ServerEvent {
                        request_id: 0,
                        session: Some(session_key.clone()),
                        kind: norte_code_wire::ServerEventKind::AttachmentState(
                            norte_code_wire::AttachmentStateEvent {
                                client_id: Some(revoked_client_id),
                                revoked: true,
                                mode: AttachMode::Observer,
                                active_turn: None,
                            },
                        ),
                    },
                )
                .await?;
            }
            Ok(output)
        }
    }
}

#[cfg(test)]
#[path = "../../tests/flows/attach.rs"]
mod tests;
