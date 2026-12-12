//! Creation and session-scoped overrides at the RAEP boundary.
use norte_code_wire::{ClientRequestKind, SessionKey};
use raep_types::Envelope;
use serde_json::Value;

use super::{HostError, NorteCodeRaepHost, ServiceFailure, decode_override};
impl NorteCodeRaepHost {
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
        let profile = self
            .runtime
            .profile(agent_id)
            .map_err(HostError::InvalidFrame)?
            .id
            .clone();
        let key = self
            .runtime
            .service
            .start_session_for(profile, title)
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        self.claim_session(key.as_str(), principal).await?;
        if let Some(value) = agent_override {
            self.apply_agent_override(key.as_str(), value).await?;
        }
        Ok(key.to_string())
    }
    pub(crate) async fn create_defined_session(
        &self,
        request: norte_code_wire::overrides::DefinedSessionRequest<
            norte_code_config::AgentSelection,
        >,
        principal: &str,
    ) -> Result<String, HostError> {
        if matches!(
            &request.agent_selection,
            norte_code_config::AgentSelection::Definition(_)
        ) && request.agent_id.is_some()
        {
            return Err(HostError::InvalidFrame(
                "a full definition cannot select another registered agent".into(),
            ));
        }
        if matches!(
            &request.agent_selection,
            norte_code_config::AgentSelection::Override(_)
        ) && request.agent_id.as_deref().is_none_or(str::is_empty)
        {
            return Err(HostError::InvalidFrame(
                "an override requires an explicit registered base".into(),
            ));
        }
        let anchor = request
            .agent_id
            .as_deref()
            .unwrap_or_else(|| self.runtime.default_agent());
        if !self.principal_may_use_agent(principal, anchor) {
            return Err(HostError::InvalidFrame(
                "agent authority unavailable".into(),
            ));
        }
        let key = self
            .runtime
            .service
            .start_defined_session(
                anchor,
                request.agent_selection,
                request.provider,
                request.model,
                request.title,
            )
            .await
            .map_err(|e| HostError::Service(ServiceFailure::caused_by(e)))?;
        self.claim_session(key.as_str(), principal).await?;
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
}
