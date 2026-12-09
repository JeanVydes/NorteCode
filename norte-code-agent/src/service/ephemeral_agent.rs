//! An optional user-level persona belongs to a live session, never its profile.
use super::{Service, ServiceError};
use norte::{Continuation, Layer, LayerContext, Message, ModelRequest, ModelStream};
use norte_code_wire::{SessionKey, overrides::EphemeralAgent};
use std::sync::Arc;

impl Service {
    /// Starts a fresh session under the selected profile with additional user instructions.
    ///
    /// # Errors
    ///
    /// Returns a service error if the base profile or the new session cannot be resolved.
    pub async fn start_ephemeral_session(
        &self,
        profile: String,
        title: Option<String>,
        persona: EphemeralAgent,
    ) -> Result<SessionKey, ServiceError> {
        let key = self.start_session_for(profile, title).await?;
        self.sessions
            .require_mut(&key, |entry| entry.live.persona = Some(Arc::new(persona)))?;
        Ok(key)
    }

    pub(super) fn persona_layer(&self, key: &SessionKey) -> Option<Arc<dyn Layer>> {
        let persona = self
            .sessions
            .read(key, |entry| entry.live.persona.clone())
            .flatten()?;
        Some(Arc::new(PersonaLayer(persona)))
    }
}

struct PersonaLayer(Arc<EphemeralAgent>);

#[async_trait::async_trait]
impl Layer for PersonaLayer {
    fn name(&self) -> &'static str {
        "ephemeral_persona"
    }

    async fn wrap(
        &self,
        context: &LayerContext,
        mut request: ModelRequest,
        next: &dyn Continuation,
    ) -> norte::Result<ModelStream> {
        // Preserve the complete system prefix and its trust level. The persona
        // is user material; it is not a system message or a tool policy.
        let at = request
            .messages
            .iter()
            .take_while(|msg| msg.role.is_instruction())
            .count();
        request.messages.insert(
            at,
            Message::user(format!(
                "Additional user instructions:\n{}",
                self.0.instructions()
            )),
        );
        next.call(context, request).await
    }
}
