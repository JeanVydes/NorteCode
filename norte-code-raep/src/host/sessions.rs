//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

use crate::payloads::payload;
use norte_code_agent::Service;
use norte_code_wire::{ClientRequestKind, SessionKey};
use raep_types::{AttachMode, Envelope, SessionAttach, StandardFrameType};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::capabilities::*;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::payloads::*;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::stores::*;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::*;

use super::NorteCodeRaepHost;

impl NorteCodeRaepHost {
    /// Removes every session and all operational data while preserving the
    /// service configuration and installed catalogues.
    ///
    /// # Errors
    ///
    /// Returns an error if a running turn cannot be stopped or a durable data
    /// store cannot be cleared.
    pub async fn clear_data(&self) -> Result<usize, HostError> {
        self.turn_handles.abort_all().await;
        let mut sessions = std::collections::BTreeSet::new();
        for service in self.services.values() {
            sessions.extend(
                service
                    .list_live_sessions()
                    .await
                    .into_iter()
                    .map(|info| info.session.as_str().to_owned()),
            );
        }
        let owners = self.state.lock().await.session_owners.clone();
        let count = sessions.len();
        for session in sessions {
            let owner = owners.get(&session).map_or("", String::as_str);
            self.delete_session(&session, owner).await?;
        }
        for service in self.services.values() {
            service
                .clear_data()
                .await
                .map_err(|error| HostError::Service(error.to_string()))?;
        }
        if let Some(index) = &self.upload_index {
            index.clear().await?;
        }
        self.clear_bundle_artifacts().await?;
        self.clear_legacy_pins().await?;
        let replay = Arc::clone(&self.replay);
        tokio::task::spawn_blocking(move || replay.clear())
            .await
            .map_err(|error| HostError::Replay(format!("replay cleanup task: {error}")))??;
        *self.state.lock().await = HostState::default();
        Ok(count)
    }

    async fn clear_bundle_artifacts(&self) -> Result<(), HostError> {
        let root = self.config.replay_dir.clone();
        tokio::task::spawn_blocking(move || {
            for name in ["imports", "exports"] {
                let path = root.join(name);
                match std::fs::remove_dir_all(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(HostError::Artifact(format!(
                            "could not clear {name}: {error}"
                        )));
                    }
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| HostError::Artifact(format!("artifact cleanup task: {error}")))?
    }

    async fn clear_legacy_pins(&self) -> Result<(), HostError> {
        let Some(path) = self.config.legacy_pins_dir.clone() else {
            return Ok(());
        };
        tokio::task::spawn_blocking(move || {
            for path in [path.clone(), path.with_file_name("pins.migrated")] {
                match std::fs::remove_dir_all(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(HostError::Artifact(format!(
                            "could not clear legacy pins: {error}"
                        )));
                    }
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| HostError::Artifact(format!("pins cleanup task: {error}")))?
    }

    pub(crate) fn service_for_agent(&self, agent_id: &str) -> Result<Arc<Service>, HostError> {
        let requested = if agent_id.is_empty() {
            &self.config.agent_id
        } else {
            agent_id
        };
        self.services
            .get(requested)
            .cloned()
            .ok_or_else(|| HostError::InvalidFrame(format!("unknown agent `{requested}`")))
    }
    pub(crate) fn service_for_session(&self, session_id: &str) -> Result<Arc<Service>, HostError> {
        let agent_id = self.agent_for_session(session_id);
        self.service_for_agent(&agent_id)
    }
    pub(crate) fn agent_for_session(&self, session_id: &str) -> String {
        self.session_owner(session_id)
    }
    /// The agent that created the session, when the services know.
    ///
    /// A service whose own record says it made the session wins. Otherwise the
    /// store is the tie-breaker: in a multi-agent host every service sees the
    /// shared records, so a stored profile is only trusted when it names the
    /// service's key; an in-memory service with its own store remaining unique
    /// is also honoured.
    pub(crate) fn session_owner(&self, session_id: &str) -> String {
        let key = norte_code_wire::SessionKey::new(session_id);
        let stored = |service: &Arc<Service>| service.stored_agent_profile(&key);
        if let Some(agent_id) = self.services.iter().find_map(|(agent_id, service)| {
            stored(service)
                .flatten()
                .filter(|profile| profile == agent_id)
                .map(|_| agent_id.clone())
        }) {
            return agent_id;
        }
        let holders = self
            .services
            .iter()
            .filter(|(_, service)| stored(service).is_some())
            .map(|(agent_id, _)| agent_id.to_owned())
            .collect::<Vec<_>>();
        if let [agent_id] = holders.as_slice() {
            return agent_id.clone();
        }
        self.services
            .iter()
            .find_map(|(_, service)| stored(service))
            .flatten()
            .unwrap_or_else(|| self.config.agent_id.clone())
    }
    /// The RAEP `session_summary` for every session `principal` may see,
    /// newest first: what was last worked on is what was last updated, so
    /// the list reads in the order you worked.
    pub async fn session_summaries(&self, principal: &str) -> Vec<norte_code_wire::SessionSummary> {
        let owners = {
            let state = self.state.lock().await;
            state.session_owners.clone()
        };
        let now = now_millis();
        // Services restore from the same directory, but only the session's
        // owner receives subsequent mutations. Ignore other services' copies.
        let mut live = Vec::new();
        for (agent_id, service) in &self.services {
            live.extend(
                service
                    .list_sessions()
                    .into_iter()
                    .filter(|info| self.session_owner(info.session.as_str()) == *agent_id),
            );
        }
        by_recent_first(&mut live);
        live.into_iter()
            .filter(|info| {
                owners
                    .get(info.session.as_str())
                    .is_none_or(|owner| owner == principal)
            })
            .map(|info| self.session_summary_value(&info, now))
            .collect()
    }
    /// Returns one `session_summary`.
    ///
    /// `None` means the session does not exist or belongs to another principal,
    /// which the HTTP resource answers as `404` rather than leaking existence.
    pub async fn session_summary(
        &self,
        session_id: &str,
        principal: &str,
    ) -> Option<norte_code_wire::SessionSummary> {
        let owner = self
            .state
            .lock()
            .await
            .session_owners
            .get(session_id)
            .cloned();
        if owner.is_some_and(|owner| owner != principal) {
            return None;
        }
        let service = self.service_for_session(session_id).ok()?;
        let info = service
            .sessions()
            .into_iter()
            .find(|info| info.session.as_str() == session_id)?;
        Some(self.session_summary_value(&info, now_millis()))
    }
    /// Returns child sessions only when the principal owns the parent session.
    pub async fn child_sessions(
        &self,
        parent_session_id: &str,
        principal: &str,
    ) -> Option<Vec<norte_code_agent::service::ChildSessionSummary>> {
        self.session_summary(parent_session_id, principal).await?;
        let service = self.service_for_session(parent_session_id).ok()?;
        Some(service.children_of(&SessionKey::new(parent_session_id)))
    }
    pub(crate) fn session_summary_value(
        &self,
        info: &norte_code_wire::SessionInfo,
        now: i64,
    ) -> norte_code_wire::SessionSummary {
        let created_at = info
            .created_at
            .as_deref()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .map_or(now, |value| value.timestamp_millis());
        // The update time is the last turn the session finished; a session
        // that has never run one honestly shows its creation moment instead
        // of pretending "now".
        let updated_at = info
            .updated_at
            .as_deref()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .map_or(created_at, |value| value.timestamp_millis());
        let turn_count = info.turn_count.unwrap_or(0);
        let agent_id = self.session_owner(&info.session.to_string());
        norte_code_wire::SessionSummary {
            session_id: info.session.as_str().to_owned(),
            title: info.title.clone(),
            title_source: info.title_source,
            labels: BTreeMap::new(),
            pinned: false,
            archived: info.archived,
            status: if self
                .services
                .values()
                .any(|service| service.session_imported_suspended(&info.session))
            {
                norte_code_wire::SessionStatus::Suspended
            } else {
                norte_code_wire::SessionStatus::Active
            },
            agent: Some(norte_code_wire::AgentRef {
                id: agent_id,
                version: self.config.server_version.clone(),
            }),
            model: info.model.clone().map(|id| norte_code_wire::AgentRef {
                id,
                version: String::new(),
            }),
            provider: info.provider.clone(),
            reasoning: info.reasoning.clone(),
            parent_session_id: info.parent.as_ref().map(ToString::to_string),
            created_at: Some(created_at),
            updated_at: Some(updated_at),
            last_activity_at: info
                .last_activity_at
                .as_deref()
                .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .map_or(Some(updated_at), |value| Some(value.timestamp_millis())),
            turn_count: Some(turn_count),
            has_pending: Some(false),
        }
    }
    /// Creates a session through the management API and records its owner.
    ///
    /// # Errors
    ///
    /// Returns a service error when the session cannot be created.
    pub async fn create_session(
        &self,
        agent_id: &str,
        title: Option<String>,
        agent_override: Option<&Value>,
        principal: &str,
    ) -> Result<String, HostError> {
        let key = self
            .service_for_agent(agent_id)?
            .start_session(title)
            .await
            .map_err(|error| HostError::Service(error.to_string()))?;
        self.claim_session(key.as_str(), principal).await?;
        if let Some(value) = agent_override {
            self.apply_agent_override(key.as_str(), value).await?;
        }
        Ok(key.to_string())
    }
    /// Applies a `SESSION_CONFIGURE`-shaped override to a session.
    ///
    /// # Errors
    ///
    /// Returns an error when the override is malformed or the service refuses
    /// one of the settings it names.
    pub(crate) async fn apply_agent_override(
        &self,
        session_id: &str,
        value: &Value,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let decoded = decode_override(value)?;
        validate_override(decoded.0.as_ref(), decoded.1.as_ref())?;
        let session = SessionKey::new(session_id);
        let mut frames = Vec::new();
        if let Some((provider, model_id)) = decoded.1 {
            frames.extend(
                self.submit_service(
                    session_id,
                    ClientRequestKind::SetModel {
                        session: session.clone(),
                        provider,
                        model: model_id,
                    },
                )
                .await?,
            );
        }
        if let Some(reasoning) = decoded.0 {
            frames.extend(
                self.submit_service(
                    session_id,
                    ClientRequestKind::SetReasoning {
                        session: session.clone(),
                        scope: norte_code_wire::ReasoningScope::Session,
                        reasoning,
                    },
                )
                .await?,
            );
        }
        Ok(frames)
    }

    /// Renames a session through the management API.
    ///
    /// Returns `false` when the session is unknown or belongs to another
    /// principal.
    ///
    /// # Errors
    ///
    /// Returns a service error when the rename cannot be persisted.
    pub async fn rename_session(
        &self,
        session_id: &str,
        title: &str,
        principal: &str,
    ) -> Result<bool, HostError> {
        if self.session_summary(session_id, principal).await.is_none() {
            return Ok(false);
        }
        self.service_for_session(session_id)?
            .rename(&SessionKey::new(session_id), title)
            .await
            .map_err(|error| HostError::Service(error.to_string()))?;
        Ok(true)
    }
    /// Deletes a session through the management API.
    ///
    /// Returns `false` when the session is unknown or belongs to another
    /// principal.
    ///
    /// # Errors
    ///
    /// Returns a service error when the delete is rejected.
    pub async fn delete_session(
        &self,
        session_id: &str,
        principal: &str,
    ) -> Result<bool, HostError> {
        if self.session_summary(session_id, principal).await.is_none() {
            return Ok(false);
        }
        let service = self.service_for_session(session_id)?;
        let mut pending = vec![SessionKey::new(session_id)];
        let mut session_ids = BTreeSet::new();
        while let Some(parent) = pending.pop() {
            if !session_ids.insert(parent.clone()) {
                continue;
            }
            pending.extend(
                service
                    .children_of(&parent)
                    .into_iter()
                    .map(|child| SessionKey::new(child.session_id)),
            );
        }
        let events = service
            .submit(norte_code_wire::ClientRequest {
                request_id: 0,
                kind: ClientRequestKind::DeleteSession {
                    session: SessionKey::new(session_id),
                },
            })
            .await
            .map_err(|error| HostError::Service(error.to_string()))?;
        self.collect_service_events(session_id, events).await?;
        {
            let mut state = self.state.lock().await;
            for session in &session_ids {
                let id = session.as_str();
                state.session_owners.remove(id);
                state.attachments.remove(id);
            }
            state
                .session_create_keys
                .retain(|_, created| !session_ids.iter().any(|id| id.as_str() == created));
        }
        for session in session_ids {
            self.remove_replay(session.as_str()).await?;
            if let Some(index) = &self.upload_index {
                index.delete_session(session.as_str()).await?;
            }
        }
        Ok(true)
    }
    /// Returns the session a previous `Idempotency-Key` created.
    pub async fn session_for_create_key(&self, key: &str) -> Option<String> {
        self.state
            .lock()
            .await
            .session_create_keys
            .get(key)
            .cloned()
    }
    /// Remembers the session created for an `Idempotency-Key`.
    ///
    /// The map keeps the same bound as the command idempotency cache so a
    /// client that sends a fresh key on every create cannot grow it without
    /// limit.
    pub async fn remember_create_key(&self, key: &str, session_id: &str) {
        let mut state = self.state.lock().await;
        state
            .session_create_keys
            .insert(key.to_owned(), session_id.to_owned());
        state.session_create_order.push_back(key.to_owned());
        while state.session_create_order.len() > self.config.idempotency_capacity {
            if let Some(oldest) = state.session_create_order.pop_front() {
                state.session_create_keys.remove(&oldest);
            }
        }
    }
    pub(crate) async fn restore_session_owners(
        &self,
        owners: std::collections::HashMap<String, String>,
    ) {
        self.state.lock().await.session_owners = owners;
    }
    pub(crate) async fn claim_session(
        &self,
        session_id: &str,
        principal: &str,
    ) -> Result<(), HostError> {
        let mut state = self.state.lock().await;
        match state.session_owners.get(session_id) {
            Some(owner) if owner != principal => Err(HostError::InvalidFrame(
                "session belongs to another principal".to_owned(),
            )),
            Some(_) => Ok(()),
            None => {
                if let Some(index) = &self.upload_index {
                    index.claim_session(session_id, principal).await?;
                }
                state
                    .session_owners
                    .insert(session_id.to_owned(), principal.to_owned());
                Ok(())
            }
        }
    }
    /// Returns replay frames strictly after `last_seq`.
    ///
    /// A request older than what the session's file still holds comes back
    /// empty and truncated, so the client reloads history instead of
    /// pretending the stream is whole.
    ///
    /// # Errors
    ///
    /// Returns an error when the replay file cannot be read.
    #[allow(clippy::too_many_lines)]
    pub(crate) async fn attach(
        &self,
        frame: Envelope<Value>,
        lifetime: super::attachments::AttachmentLifetime,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let client_id = super::client_id_from_frame(&frame);
        let attach: SessionAttach = serde_json::from_value(frame.payload)?;
        let client_capabilities = attach.capabilities.clone().unwrap_or_default();
        let job_turn_policy = parse_job_turn_policy(attach.options.as_ref())?;
        let mode = attach.mode.unwrap_or(AttachMode::Controller);
        let is_controller = mode == AttachMode::Controller;
        if mode == AttachMode::Observer && job_turn_policy.is_some() {
            return Err(HostError::InvalidFrame(
                "FORBIDDEN: observer attachments cannot configure job_turn_policy".to_owned(),
            ));
        }
        let agent_id = if attach.agent_id.is_empty() {
            self.config.agent_id.clone()
        } else {
            attach.agent_id.clone()
        };
        let service = self.service_for_agent(&agent_id)?;
        let (session_id, created) = if frame.session_id.is_empty() {
            let key = service
                .start_session(None)
                .await
                .map_err(|error| HostError::Service(error.to_string()))?;
            (key.to_string(), true)
        } else {
            (frame.session_id.clone(), false)
        };
        let exists = created
            || self
                .service_for_session(&session_id)
                .ok()
                .and_then(|service| service.session_title(&SessionKey::new(session_id.clone())))
                .is_some()
            || service
                .session_title(&SessionKey::new(session_id.clone()))
                .is_some()
            || service
                .session_spec(&SessionKey::new(session_id.clone()))
                .is_some()
            || service
                .sessions()
                .iter()
                .any(|session| session.session.as_str() == session_id);
        // A session this host cannot find is not created here, whatever
        // `create_if_missing` says: the id was chosen by the client, and
        // binding a fresh engine session to it would resurrect a deleted
        // session — and fail later with a store error naming an internal id.
        // A new session is made by attaching with an empty id, or by POSTing
        // one; reusing an id that is gone is "not found".
        if !exists {
            return Err(HostError::InvalidFrame("session not found".to_owned()));
        }
        if is_controller
            && attach.takeover == Some(false)
            && self
                .state
                .lock()
                .await
                .attachments
                .get(&session_id)
                .is_some_and(|attachments| {
                    attachments.has_controller_other_than(client_id.as_deref())
                })
        {
            return Err(HostError::InvalidFrame(
                "SESSION_BUSY: another client currently controls this session".to_owned(),
            ));
        }
        // `agent_mismatch` (RFC 6): for an existing session, the requested
        // agent must equal the session's current agent.
        if exists && !created {
            let current_agent = self.agent_for_session(&session_id);
            if current_agent != agent_id {
                return Err(HostError::InvalidFrame(format!(
                    "agent_mismatch: session runs agent `{current_agent}`"
                )));
            }
        }
        service
            .touch_session(&SessionKey::new(session_id.clone()))
            .await
            .map_err(|error| HostError::Service(error.to_string()))?;
        // A ghost record (its stored session is gone) would fail this attach
        // later with an id nobody sent; it is cleared here, where a client is
        // opening the session, and not on every list refresh.
        service.prune_orphaned_sessions().await;
        // `agent_override` on attach (RFC 6/7): same fragment as in
        // `SESSION_CONFIGURE`. Applied through the same translation, after
        // the session is bound but before `SESSION_ATTACHED` is emitted.
        let override_frames = match attach.agent_override.as_ref() {
            Some(value) => self.apply_agent_override(&session_id, value).await?,
            None => Vec::new(),
        };
        self.state
            .lock()
            .await
            .session_agents
            .insert(session_id.clone(), agent_id.clone());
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
                let to_seq = window
                    .frames
                    .iter()
                    .filter_map(|frame| frame.seq)
                    .max()
                    .unwrap_or(after);
                (
                    window.frames,
                    norte_code_wire::ReplayMeta {
                        from_seq: Some(after.saturating_add(1)),
                        to_seq: Some(to_seq),
                        truncated: window.truncated,
                    },
                )
            }
            None => (
                Vec::new(),
                norte_code_wire::ReplayMeta {
                    from_seq: None,
                    to_seq: None,
                    truncated: false,
                },
            ),
        };
        let last_seq = self.current_seq(&session_id).await;
        let session_key = SessionKey::new(session_id.clone());
        if let Some(turn) = service.session_active_turn_id(&session_key)
            && let Ok(turn_id) = raep_types::TurnId::new(turn.to_string())
        {
            let mut state = self.state.lock().await;
            state.turns.set_alias(
                &session_id,
                turn,
                turn_id.clone(),
                self.config.idempotency_capacity,
            );
            state.turns.activate(&session_id, turn_id);
        }
        let active_turn = {
            let book = &self.state.lock().await.turns;
            let running = book.active(&session_id);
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
        service
            .activate_imported_session(&session_key)
            .await
            .map_err(|error| HostError::Service(error.to_string()))?;
        if !service.set_job_turn_policy(
            &session_key,
            job_turn_policy.unwrap_or(norte_code_wire::JobTurnPolicy::Always),
        ) {
            return Err(HostError::InvalidFrame(
                "session not found while applying job_turn_policy".to_owned(),
            ));
        }
        let title = service.session_title(&SessionKey::new(session_id.clone()));
        let history = service
            .session_history_with_provenance(&SessionKey::new(session_id.clone()))
            .await
            .map_err(|error| HostError::Service(error.to_string()))?;
        let history_start = history.len().saturating_sub(20);
        let history_summary = history
            .into_iter()
            .skip(history_start)
            .map(|(turn, role, kind, text, timestamp, origin, call_id)| {
                history_item_value(HistoryItemView {
                    turn,
                    role,
                    kind,
                    text,
                    timestamp,
                    rewound: false,
                    origin,
                    max_content_bytes: Some(2 * 1024),
                    call_id,
                })
            })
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
        let revoked_client_ids = {
            let mut state = self.state.lock().await;
            let attachment = super::attachments::Attachment {
                id: frame.id.clone(),
                client_id: client_id.clone(),
                mode,
                capabilities: client_capabilities,
                lifetime,
            };
            match state.attachments.get_mut(&session_id) {
                Some(attachments)
                    if is_controller
                        && attach.takeover == Some(false)
                        && attachments.has_controller_other_than(client_id.as_deref()) =>
                {
                    return Err(HostError::InvalidFrame(
                        "SESSION_BUSY: another client currently controls this session".to_owned(),
                    ));
                }
                Some(attachments) => attachments.open(attachment),
                None => {
                    state.attachments.insert(
                        session_id.clone(),
                        super::attachments::Attachments::new(attachment),
                    );
                    Vec::new()
                }
            }
        };
        for revoked_client_id in revoked_client_ids {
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

/// The moment the list should sort by: the last time anything touched the
/// session's head, or its creation when it was never run.
fn recency(info: &norte_code_wire::SessionInfo) -> i64 {
    chrono::DateTime::parse_from_rfc3339(
        info.last_activity_at
            .as_deref()
            .or(info.updated_at.as_deref())
            .unwrap_or_default(),
    )
    .map_or_else(
        |_| {
            info.created_at
                .as_deref()
                .and_then(|created| chrono::DateTime::parse_from_rfc3339(created).ok())
                .map_or(i64::MIN, |value| value.timestamp_millis())
        },
        |value| value.timestamp_millis(),
    )
}

/// Newest first; two sessions never touched keep creation order.
fn by_recent_first(sessions: &mut [norte_code_wire::SessionInfo]) {
    sessions.sort_by_key(|info| std::cmp::Reverse(recency(info)));
}

#[cfg(test)]
#[path = "../../tests/unit/host/sessions.rs"]
mod tests;
