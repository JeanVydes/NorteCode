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
            pending.extend(self.sessions.inspect(|records| {
                records
                    .iter()
                    .filter(|(_, record)| {
                        record.durable.delegation.parent_client.as_ref() == Some(&parent)
                    })
                    .map(|(key, _)| key.clone())
                    .collect::<Vec<_>>()
            }));
        }
        let mut retiring = Vec::with_capacity(descendants.len());
        for session in descendants {
            let lease = self.turns.retire(&session)?;
            if let Ok((engine, _, _)) = self.require_record(&session) {
                self.jobs.cancel_session(engine);
            }
            retiring.push((session, lease));
        }
        // No row is removed if an existing execution cannot yield its permit.
        for (_, lease) in &mut retiring {
            lease.drain().await?;
        }
        for (key, lease) in retiring.into_iter().rev() {
            self.delete_one_session(&key).await?;
            lease.finish();
        }
        Ok(())
    }

    async fn delete_one_session(&self, key: &SessionKey) -> Result<(), ServiceError> {
        let _writer = self.sessions.writer(key).await?;
        let (id, _, _) = self.require_record(key)?;
        let parent = self
            .sessions
            .read(key, |record| {
                record.durable.delegation.parent_client.clone()
            })
            .flatten();
        self.cancel_turn(key);
        self.jobs.cancel_session(id);
        self.plans
            .remove_session_folder(key)
            .await
            .map_err(ServiceError::Plan)?;
        self.directory.delete_session(key.as_str()).await?;
        self.sessions
            .remove_current(key, id)
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        if let Some(parent) = parent {
            self.children.remove(&parent, key);
        }
        Ok(())
    }
}
