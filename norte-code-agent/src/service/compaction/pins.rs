//! Preserve pins by exact graph coordinates; an optional selector must not act on an ambiguous mapping.
use super::{Service, ServiceError, SessionKey};
use crate::service::compaction_mechanism::pinned_turn_indices;
use std::collections::HashSet;
impl Service {
    pub(super) async fn compaction_pins(
        &self,
        key: &SessionKey,
        old: norte::SessionId,
        len: usize,
        strict: bool,
    ) -> Result<HashSet<usize>, ServiceError> {
        let (boundaries, pinned) = {
            self.sessions.inspect(|sessions| {
                sessions.get(key).map_or_else(
                    || (Vec::new(), Vec::new()),
                    |record| {
                        (
                            record.durable.turn_boundaries.clone(),
                            record
                                .durable
                                .pinned_turn_ids
                                .iter()
                                .cloned()
                                .collect::<Vec<_>>(),
                        )
                    },
                )
            })
        };
        let pinned_turns: Vec<u64> = pinned
            .iter()
            .filter_map(|id| self.history_turn_number(key, id))
            .collect();
        let unknown = || {
            ServiceError::Compaction("retention strategy: unresolved pin in source graph".into())
        };
        if strict && pinned_turns.len() != pinned.len() {
            return Err(unknown());
        }
        if pinned_turns.is_empty() {
            return Ok(HashSet::new());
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
            return if strict {
                Err(unknown())
            } else {
                Ok(HashSet::new())
            };
        };
        if strict
            && pinned_turns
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
