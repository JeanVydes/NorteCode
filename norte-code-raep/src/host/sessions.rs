//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

use norte_code_agent::Service;
use norte_code_wire::{ClientRequestKind, SessionKey};
use raep_types::Envelope;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[allow(clippy::wildcard_imports)]
#[allow(unused_imports)]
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
                .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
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
                        return Err(HostError::Artifact(ArtifactError::Cleanup {
                            task: "artifact",
                            source: Box::new(error),
                        }));
                    }
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| {
            HostError::Artifact(ArtifactError::Cleanup {
                task: "artifact",
                source: Box::new(error),
            })
        })?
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
                        return Err(HostError::Artifact(ArtifactError::Cleanup {
                            task: "pins",
                            source: Box::new(error),
                        }));
                    }
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| {
            HostError::Artifact(ArtifactError::Cleanup {
                task: "pins",
                source: Box::new(error),
            })
        })?
    }

    /// The service that serves `agent_id`, or the configured default when it
    /// is empty.
    ///
    /// # Errors
    ///
    /// Returns an error when no configured agent has that id.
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
        agent_override: Option<&norte_code_wire::overrides::AgentOverride>,
        principal: &str,
    ) -> Result<String, HostError> {
        let key = self
            .service_for_agent(agent_id)?
            .start_session(title)
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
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
        value: &norte_code_wire::overrides::AgentOverride,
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
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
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
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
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
