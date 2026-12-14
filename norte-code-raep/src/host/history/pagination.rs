//! Page boundaries must respect the unit of the continuation cursor.
use super::HostError;
use norte_code_wire::{HistoryItemPayload, HistoryPagePayload};

pub(super) fn page(
    mut rows: Vec<(Option<u64>, HistoryItemPayload)>,
    before: Option<u64>,
    limit: usize,
    cursor_in_active_history: bool,
) -> Result<HistoryPagePayload, HostError> {
    rows.sort_by_key(|(turn, item)| (*turn, item.timestamp));
    if let Some(before) = before {
        if !cursor_in_active_history && !rows.iter().any(|(turn, _)| *turn == Some(before)) {
            return Err(HostError::InvalidFrame(format!(
                "TURN_NOT_FOUND: turn_{before} is not in this session's indexed history"
            )));
        }
        rows.truncate(rows.partition_point(|(turn, _)| *turn < Some(before)));
    }
    let target = rows.len().saturating_sub(limit);
    let boundary = rows.get(target).and_then(|(turn, _)| *turn);
    let start = rows.partition_point(|(turn, _)| *turn < boundary);
    let next = if start > 0 {
        rows.iter()
            .skip(start)
            .take_while(|(group, _)| *group == boundary)
            .find_map(|(_, item)| item.turn_id.clone())
    } else {
        None
    };
    Ok(HistoryPagePayload {
        earlier_history_unavailable: false,
        items: rows.into_iter().skip(start).map(|(_, item)| item).collect(),
        has_more: next.is_some(),
        next,
    })
}

#[cfg(test)]
#[path = "../../../tests/unit/host/history_pages.rs"]
mod tests;
