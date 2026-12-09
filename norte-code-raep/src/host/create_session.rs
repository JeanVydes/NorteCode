//! Creation and session-scoped overrides at the RAEP boundary.
use norte_code_wire::{ClientRequestKind, SessionKey};
use raep_types::Envelope;
use serde_json::Value;

use super::{HostError, NorteCodeRaepHost, ServiceFailure, decode_override, validate_override};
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
        let persona = agent_override.and_then(|value| value.ephemeral_agent.as_ref());
        if persona.is_some()
            && agent_override.is_some_and(|value| {
                value.model.is_some() || value.reasoning.is_some() || value.provider.is_some()
            })
        {
            return Err(HostError::InvalidFrame(
                "configure model and reasoning separately from ephemeral_agent".into(),
            ));
        }
        let key = match persona {
            Some(persona) => {
                self.runtime
                    .service
                    .start_ephemeral_session(profile, title, persona.clone())
                    .await
            }
            None => self.runtime.service.start_session_for(profile, title).await,
        }
        .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        self.claim_session(key.as_str(), principal).await?;
        if persona.is_none()
            && let Some(value) = agent_override
        {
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
}
