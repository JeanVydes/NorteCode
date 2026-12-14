//! Discover only principal-owned identifiers. Discovery never grants access.
use super::{
    AgentDescriptor, AgentId, ExistingSessions, Principal, ResourceRef, RuntimeError, SessionId,
    SessionKey,
};
use std::collections::BTreeMap;

impl ExistingSessions {
    pub(super) async fn directory(
        &self,
        principal: &Principal,
    ) -> Result<Vec<AgentDescriptor>, RuntimeError> {
        let owners = self
            .uploads
            .session_owners()
            .await
            .map_err(|_| unavailable())?;
        let mut resources = BTreeMap::<String, Vec<ResourceRef>>::new();
        for (key, owner) in owners {
            if owner != principal.subject.as_str() {
                continue;
            }
            let key = SessionKey::new(key);
            if !self.visible_session(&key) {
                continue;
            }
            let profile = self
                .service
                .stored_agent_profile(&key)
                .flatten()
                .ok_or_else(unavailable)?;
            let session =
                SessionId::new(key.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)?;
            resources
                .entry(profile)
                .or_default()
                .push(ResourceRef::Session(session));
        }
        let mut profiles = self.service.configured_profile_ids();
        profiles.sort();
        profiles.sort_by_key(|id| id != self.agent.as_str());
        let mut agents = Vec::with_capacity(profiles.len());
        for id in profiles {
            let profile = self
                .service
                .configured_profile(&id)
                .ok_or_else(unavailable)?;
            let mut owned = resources.remove(&id).unwrap_or_default();
            owned.sort();
            agents.push(AgentDescriptor {
                id: AgentId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)?,
                name: profile.name,
                description: None,
                resources: owned,
            });
        }
        // Discover has no paging parameter. Never silently drop visible roots.
        if serde_json::to_vec(&agents)
            .map_err(|_| unavailable())?
            .len()
            > usize::try_from(self.config.max_frame_bytes.min(super::super::FRAME_BYTES))
                .map_err(|_| unavailable())?
        {
            return Err(unavailable());
        }
        Ok(agents)
    }
}

fn unavailable() -> RuntimeError {
    RuntimeError::Failed {
        message: "session discovery unavailable or over limit".into(),
        retryable: false,
    }
}
