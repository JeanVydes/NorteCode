//! What the spawn job can ask of its host, without access to other sessions
//! or unrestricted control over the parent or child.
use super::{SubagentOutcome, updates::emit_child_update};
use crate::service::Service;
use norte::SessionId;
use std::sync::Arc;
pub(in crate::service) trait SpawnControl: Send + Sync {
    fn authorize(&self, parent: SessionId, profile: Option<&str>) -> Result<(), String>;
    fn completed(self: Arc<Self>, parent: SessionId, outcome: &SubagentOutcome);
}

impl SpawnControl for Service {
    fn authorize(&self, parent: SessionId, profile: Option<&str>) -> Result<(), String> {
        let key = self
            .sessions
            .key_for(parent)
            .ok_or_else(|| "spawn_agent: parent session is unknown".to_owned())?;
        let config = self
            .profile_for_session(&key)
            .map_err(|error| error.to_string())?;
        let max_depth = u32::try_from(
            config
                .delegation
                .max_depth
                .min(self.delegation_limits().max_depth),
        )
        .unwrap_or(u32::MAX);
        if self.depth_of(&key) >= max_depth {
            return Err(format!(
                "BUDGET_EXCEEDED: maximum delegation depth ({max_depth}) reached at this session"
            ));
        }
        self.subagent_settings(&key, profile)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn completed(self: Arc<Self>, parent: SessionId, outcome: &SubagentOutcome) {
        self.schedule_auto_turn(parent);
        emit_child_update(self, parent, outcome);
    }
}
