//! Older sessions stored the checklist in the public result of the successful todo tool.
//! Preserve the text exactly, including multiline tasks. Never guess private arguments.
use super::{ExtensionError, SessionOperations, TOOL_NAME};
use norte_code_plugin_api::{
    HistoryContentPayload, HistoryItemKind, HistoryItemPayload, HistoryWindowOutcome, MessageRole,
};
use std::collections::BTreeMap;

fn text(item: &HistoryItemPayload) -> &str {
    match &item.content {
        HistoryContentPayload::Text(t) => t,
        HistoryContentPayload::Structured(t) => &t.content,
    }
}

/// Find the newest public result with a matching tool declaration in the same turn.
/// Limit total work; an unavailable or incomplete history must not look like an empty board.
pub(super) async fn visible(ops: &dyn SessionOperations) -> Result<Option<String>, ExtensionError> {
    const LIMIT: u64 = 32;
    const PAGES: usize = 8;
    // Pages arrive newest first, rows oldest first. A result can land on a
    // different page from its call; retain candidates until ownership is known.
    let mut candidates = BTreeMap::new();
    let mut confirmed = None;
    let mut position = 0;
    let mut cursor = None;
    for _ in 0..PAGES {
        match ops.history(cursor, LIMIT).await?.outcome {
            HistoryWindowOutcome::Page { items, next } => {
                if u64::try_from(items.len()).map_or(true, |n| n > LIMIT) {
                    return Err(ExtensionError::TooLarge);
                }
                for item in items.into_iter().rev().filter(|item| !item.rewound) {
                    position += 1;
                    let (Some(turn), Some(call)) = (&item.turn_id, &item.call_id) else {
                        continue;
                    };
                    let key = (turn.clone(), call.clone());
                    match (item.kind, item.role) {
                        (Some(HistoryItemKind::ToolResult), Some(MessageRole::Tool))
                            if item.truncated == Some(true) || looks_like_board(text(&item)) =>
                        {
                            let value = if item.truncated == Some(true) {
                                Err(ExtensionError::Unavailable)
                            } else {
                                Ok(text(&item).to_owned())
                            };
                            if candidates.insert(key, (position, value)).is_some() {
                                return Err(ExtensionError::Invalid);
                            }
                        }
                        (Some(HistoryItemKind::ToolCall), Some(MessageRole::Assistant)) => {
                            if let Some(candidate) = candidates.remove(&key)
                                && text(&item) == TOOL_NAME
                                && confirmed
                                    .as_ref()
                                    .is_none_or(|(rank, _)| candidate.0 < *rank)
                            {
                                confirmed = Some(candidate);
                            }
                        }
                        _ => {}
                    }
                    if confirmed
                        .as_ref()
                        .is_some_and(|(best, _)| candidates.values().all(|(rank, _)| rank > best))
                    {
                        return confirmed.map(|(_, text)| text).transpose();
                    }
                }
                if next.is_none() {
                    return confirmed.map(|(_, text)| text).transpose();
                }
                cursor = next;
            }
            HistoryWindowOutcome::ItemTooLarge => return Err(ExtensionError::TooLarge),
            HistoryWindowOutcome::EarlierHistoryUnavailable
            | HistoryWindowOutcome::ArchivedHistoryUnsupported
            | HistoryWindowOutcome::StaleCursor => return Err(ExtensionError::Unavailable),
        }
    }
    Err(ExtensionError::TooLarge)
}
fn looks_like_board(text: &str) -> bool {
    text == "(the task list is empty)"
        || text
            .lines()
            .next()
            .and_then(|line| line.strip_suffix(" done"))
            .and_then(|s| s.split_once('/'))
            .and_then(|(n, d)| Some((n.parse::<usize>().ok()?, d.parse::<usize>().ok()?)))
            .is_some_and(|(n, d)| d > 0 && n <= d)
}
