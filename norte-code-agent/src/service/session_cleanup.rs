//! Removing a session and every delegated descendant.

use std::collections::BTreeSet;

use norte_code_wire::SessionKey;

use super::{Service, ServiceError};

impl Service {
    pub(super) async fn delete_session_tree(
        self: &std::sync::Arc<Self>,
        root: &SessionKey,
    ) -> Result<(), ServiceError> {
        let _tree_guard = self.session_tree_lock.lock().await;
        self.require_record(root)?;
        let mut pending = vec![root.clone()];
        let mut descendants = Vec::new();
        let mut seen = BTreeSet::new();
        while let Some(parent) = pending.pop() {
            if !seen.insert(parent.clone()) {
                continue;
            }
            descendants.push(parent.clone());
            pending.extend(
                self.lock_sessions()
                    .iter()
                    .filter(|(_, record)| {
                        record.durable.delegation.parent_client.as_ref() == Some(&parent)
                    })
                    .map(|(key, _)| key.clone()),
            );
        }
        // Signal every active descendant before removing any records so no
        // child keeps running while its ancestors disappear.
        for session in &descendants {
            if let Ok((id, _, _)) = self.require_record(session) {
                self.cancel_turn_and_watch(session);
                self.jobs.cancel_session(id);
            }
        }
        self.await_tree_turns(&descendants).await;
        for session in descendants.into_iter().rev() {
            self.delete_one_session(&session).await?;
        }
        Ok(())
    }

    async fn await_tree_turns(&self, sessions: &[SessionKey]) {
        let deadline = tokio::time::Instant::now()
            + std::time::Duration::from_secs(super::types::CANCEL_CLOSE_GRACE + 1);
        while sessions
            .iter()
            .any(|session| self.active_turn(session).is_some())
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        for session in sessions {
            if let Some(turn) = self.active_turn(session) {
                self.close_cancelled_turn(session, turn).await;
            }
        }
    }

    async fn delete_one_session(&self, key: &SessionKey) -> Result<(), ServiceError> {
        let (id, _, _) = self.require_record(key)?;
        let parent = self
            .lock_sessions()
            .get(key)
            .and_then(|record| record.durable.delegation.parent_client.clone());
        self.cancel_turn(key);
        self.jobs.cancel_session(id);
        self.plans
            .remove_session_folder(key)
            .await
            .map_err(ServiceError::Plan)?;
        self.directory.delete_session(key.as_str()).await?;
        self.lock_sessions()
            .remove(key)
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        if let Some(parent) = parent {
            self.children.remove(&parent, key);
        }
        Ok(())
    }
}
