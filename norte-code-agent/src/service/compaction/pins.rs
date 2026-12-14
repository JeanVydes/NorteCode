//! Preserve pins by exact graph coordinates; an optional selector must not act on an ambiguous mapping.
use super::{Service, ServiceError, SessionKey};
use crate::service::compaction_mechanism::pinned_turn_indices;
use std::collections::HashSet;
impl Service {
    pub(in crate::service) async fn compaction_pins(
        &self,
        key: &SessionKey,
        old: norte::SessionId,
        len: usize,
    ) -> Result<HashSet<usize>, ServiceError> {
        let pinned = self.pinned_turns(key);
        if pinned.is_empty() {
            return Ok(HashSet::new());
        }
        let boundaries = self
            .sessions
            .read(key, |r| r.durable.turn_boundaries.clone())
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        let pinned_turns: Vec<u64> = pinned
            .iter()
            .filter_map(|id| self.history_turn_number(key, id))
            .collect();
        let unknown = || {
            ServiceError::Compaction("retention strategy: unresolved pin in source graph".into())
        };
        if pinned_turns.len() != pinned.len() {
            return Err(unknown());
        }
        let head = self
            .store
            .load(old)
            .await
            .ok()
            .and_then(|stored| stored.head);
        let chain = match head {
            Some(head) => self.store.ancestors(head).await.ok(),
            None => None,
        };
        let Some(chain) = chain.as_deref().filter(|chain| chain.len() == len) else {
            return Err(unknown());
        };
        if pinned_turns
            .iter()
            .any(|turn| pinned_turn_indices(chain, &boundaries, &[*turn], old).is_empty())
        {
            return Err(unknown());
        }
        Ok(pinned_turn_indices(chain, &boundaries, &pinned_turns, old)
            .into_iter()
            .collect())
    }
}
