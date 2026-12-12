//! What the spawn job can ask of its host, without access to other sessions
//! or unrestricted control over the parent or child.
use super::{Permit, SubagentOutcome, updates::emit_child_update};
use crate::service::{Service, SessionRecord, steering::Steered};
use norte::SessionId;
use norte_code_wire::SessionKey;
use std::sync::Arc;
#[async_trait::async_trait]
pub(in crate::service) trait SpawnControl: Send + Sync {
    fn reserve(&self, parent: SessionId, profile: Option<&str>) -> Result<Permit, String>;
    async fn settled(self: Arc<Self>, outcome: &SubagentOutcome, permit: Permit);
    fn report(self: Arc<Self>, parent: &SessionKey, message: Steered);
}

#[async_trait::async_trait]
impl SpawnControl for Service {
    fn reserve(&self, parent: SessionId, profile: Option<&str>) -> Result<Permit, String> {
        let (key, limit) = self.child_capacity_policy(parent, profile)?;
        self.subagent_gate
            .acquire(&key, limit)
            .map_err(|denied| denied.to_string())
    }
    async fn settled(self: Arc<Self>, outcome: &SubagentOutcome, permit: Permit) {
        emit_child_update(self, outcome, permit).await;
    }
    fn report(self: Arc<Self>, parent: &SessionKey, message: Steered) {
        if let Some(engine) = self.sessions.read(parent, SessionRecord::id) {
            let id = message.id.clone();
            self.steering.push(engine, message);
            self.schedule_auto_turn(engine, id);
        }
    }
}

impl Service {
    pub(in crate::service) fn child_capacity_policy(
        &self,
        parent: SessionId,
        profile: Option<&str>,
    ) -> Result<(SessionKey, usize), String> {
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
            .map_err(|e| e.to_string())?;
        Ok((key, config.delegation.max_concurrent))
    }
}
