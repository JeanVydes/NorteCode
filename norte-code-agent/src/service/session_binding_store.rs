//! Storage backends know only the content address. The host owns the canonical
//! versioned agent schema and refuses unreadable bindings instead of silently
//! restoring them with the broader authority of their registered anchor.
use super::{Config, Service, ServiceError, StoredSession};
use norte::BlobId;
use norte_code_config::SessionAgentBinding;

const MAX_BINDING_BYTES: usize = 1024 * 1024;

impl Service {
    /// Resolve the stored binding against its actual registered authority anchor.
    pub(super) fn stored_profile(
        &self,
        entry: &StoredSession,
        binding: Option<&SessionAgentBinding>,
    ) -> Result<Config, ServiceError> {
        let configured = match entry
            .stats
            .as_ref()
            .and_then(|stats| stats.agent_profile.as_deref())
        {
            Some(id) => self
                .configured_profile(id)
                .ok_or_else(|| ServiceError::UnknownProfile(id.to_owned()))?,
            None => self.config(),
        };
        match binding {
            Some(binding) => Ok(binding.resolve(&configured)?),
            None => Ok(configured),
        }
    }

    pub(super) async fn save_agent_binding(
        &self,
        binding: Option<&SessionAgentBinding>,
    ) -> Result<Option<BlobId>, ServiceError> {
        let Some(binding) = binding else {
            return Ok(None);
        };
        let bytes = serde_json::to_vec(binding)
            .map_err(|_| ServiceError::History("cannot encode session agent binding".into()))?;
        if bytes.len() > MAX_BINDING_BYTES {
            return Err(ServiceError::History(
                "session agent binding exceeds 1 MiB".into(),
            ));
        }
        Ok(Some(self.blobs.put(&bytes).await?))
    }

    pub(super) async fn load_agent_binding(
        &self,
        id: Option<BlobId>,
    ) -> Result<Option<SessionAgentBinding>, ServiceError> {
        let Some(id) = id else { return Ok(None) };
        let bytes = self.blobs.get(id).await?;
        if bytes.len() > MAX_BINDING_BYTES || BlobId::of(&bytes) != id {
            return Err(ServiceError::History(
                "session agent binding failed its content check".into(),
            ));
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| ServiceError::History("unrecognized session agent binding".into()))
    }
}
