//! Active transcript pagination, independent of transport and registry policy.
use super::{ExistingSessions, RuntimeError, SessionKey};
use norte_code_wire::{HistoryPage, HistoryPageRequest};

impl ExistingSessions {
    fn cursor(&self, key: &SessionKey, cursor: &str) -> Result<u64, RuntimeError> {
        let service = &self.service;
        service
            .history_turn_number(key, cursor)
            .filter(|number| {
                service
                    .public_turn_id(key, *number)
                    .is_some_and(|id| id.as_str() == cursor)
            })
            .ok_or(RuntimeError::NotFound)
    }

    pub(super) async fn history_page(
        &self,
        key: &SessionKey,
        request: &HistoryPageRequest,
    ) -> Result<HistoryPage, RuntimeError> {
        if !(1..=100).contains(&request.limit) {
            return Err(RuntimeError::InvalidIdentifier);
        }
        let before = request
            .before_turn_id
            .as_deref()
            .map(|cursor| self.cursor(key, cursor))
            .transpose()?;
        let limit = usize::from(request.limit);
        let (rows, known, gap) = self
            .service
            .transcript_page_candidates(key, before, limit)
            .await
            .map_err(|_| unavailable())?;
        if !known
            || request
                .before_turn_id
                .as_deref()
                .map(|cursor| self.cursor(key, cursor))
                .transpose()?
                != before
        {
            return Err(RuntimeError::NotFound);
        }

        // The service returns a sorted, whole-turn suffix plus at most one
        // older witness. Never include that witness as a partial turn.
        let boundary = rows
            .get(rows.len().saturating_sub(limit))
            .and_then(|(group, _)| *group);
        let start = rows.partition_point(|(group, _)| *group < boundary);
        let next = if start == 0 {
            None
        } else {
            let group = boundary.ok_or_else(unavailable)?;
            let cursor = self
                .service
                .public_turn_id(key, group)
                .ok_or_else(unavailable)?;
            if self.cursor(key, cursor.as_str())? != group || before.is_some_and(|n| group >= n) {
                return Err(unavailable());
            }
            Some(cursor.to_string())
        };
        let page = HistoryPage {
            earlier_history_unavailable: gap && next.is_none(),
            items: rows
                .into_iter()
                .skip(start)
                .enumerate()
                .map(|(index, (_, item))| item.into_wire(index))
                .collect(),
            has_more: next.is_some(),
            next,
        };
        // Bound serialization before the registry builds its JSON representation.
        let mut buffer = vec![0u8; super::reads::MAX_BYTES];
        serde_json::to_writer(buffer.as_mut_slice(), &page).map_err(|_| RuntimeError::Failed {
            message:
                "history page exceeds limit; reduce the limit; individual turns cannot be split"
                    .into(),
            retryable: false,
        })?;
        Ok(page)
    }
}

fn unavailable() -> RuntimeError {
    RuntimeError::Failed {
        message: "active history is unavailable".into(),
        retryable: false,
    }
}
