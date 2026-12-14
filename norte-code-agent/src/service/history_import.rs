//! Import of plain history into an explicitly suspended session.
use super::session_record::imported_history_nodes;
use super::{Service, ServiceError};
use norte_code_wire::SessionKey;

impl Service {
    /// Creates a new, suspended session containing imported plain-text
    /// user/assistant history.
    ///
    /// Imported items retain their roles and carry provenance in node
    /// metadata. System prompts, tool calls, and media are intentionally not
    /// accepted by this path.
    ///
    /// # Errors
    ///
    /// Returns an error for unsupported roles, oversized input, or failures
    /// creating/persisting the session history.
    pub async fn import_plain_history(
        &self,
        profile: String,
        title: Option<String>,
        items: Vec<super::ImportedHistoryItem>,
        imported_from: norte_code_wire::ImportedFrom,
        usage_total: Option<norte_code_wire::usage::UsageTotal>,
    ) -> Result<SessionKey, ServiceError> {
        const MAX_ITEMS: usize = 100_000;
        const MAX_TEXT_BYTES: usize = 64 * 1024 * 1024;
        let text_bytes = items
            .iter()
            .try_fold(0_usize, |total, item| total.checked_add(item.content.len()));
        if items.len() > MAX_ITEMS || text_bytes.is_none_or(|size| size > MAX_TEXT_BYTES) {
            return Err(ServiceError::History(
                "import history exceeds the item or text limit".to_owned(),
            ));
        }
        let key = self.start_session_for(profile, title).await?;
        let session_id = self
            .sessions
            .read(&key, super::session_index::SessionRecord::id)
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        let current = self.store.load(session_id).await?;
        let (nodes, parent, boundaries, current_turn) =
            imported_history_nodes(session_id, current.head, items);
        // The commit's head must be one of its own nodes. A bundle that
        // carries no history has nothing to commit, and committing an empty
        // node list with the session's existing head is rejected by the store
        //: so an export without messages could never be imported back.
        let existing_messages = match current.head {
            Some(head) => self.store.ancestors(head).await?.len(),
            None => 0,
        };
        let billed = existing_messages.saturating_add(nodes.len());
        if !nodes.is_empty() {
            self.store
                .commit(crate::runtime::Commit {
                    session_id,
                    expected_version: Some(current.version),
                    nodes,
                    head: parent,
                    phase: crate::runtime::Phase::Idle,
                    turn: current.turn,
                    metadata: None,
                })
                .await?;
        }
        {
            self.sessions.require_mut(&key, |record| {
                record.durable.turn_boundaries = boundaries;
                record.live.last_turn = current_turn;
                record.durable.imported_from = Some(imported_from);
                record.durable.imported_suspended = true;
                record.durable.accounting.billed = billed;
                if let Some(usage) = usage_total {
                    record.durable.accounting.input_tokens = usage.input_tokens.unwrap_or(0);
                    record.durable.accounting.output_tokens = usage.output_tokens.unwrap_or(0);
                    record.durable.accounting.cache_read_tokens = usage.cached_tokens.unwrap_or(0);
                    record.durable.accounting.cost =
                        usage.cost.as_ref().map_or(0.0, |cost| cost.amount);
                    record.durable.accounting.requests = usage.extra.requests.unwrap_or(0);
                    record.durable.accounting.unpriced = usage.extra.unpriced_requests.unwrap_or(0);
                }
            })?;
        }
        self.persist(&key).await?;
        Ok(key)
    }
}
