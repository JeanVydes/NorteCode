use super::*;
use norte_code_wire::{HistoryContentPayload, HistoryItemKind};

#[test]
fn mixed_turns_and_host_messages_survive_paging_without_gaps_or_duplicates() {
    use HistoryItemKind::{Assistant, Reasoning, SystemEvent, ToolCall, ToolResult, User};
    let turns = [
        (None, SystemEvent),
        (Some(1), User),
        (Some(1), ToolCall),
        (Some(1), ToolResult),
        (Some(1), Assistant),
        (None, SystemEvent),
        (Some(2), User),
        (Some(2), Reasoning),
        (Some(2), Assistant),
        (Some(3), User),
    ];
    let mut current = None;
    let rows: Vec<_> = turns
        .into_iter()
        .enumerate()
        .map(|(i, (turn, kind))| {
            current = turn.or(current);
            (
                current,
                HistoryItemPayload {
                    turn_id: turn.map(|n| format!("turn_{n}")),
                    kind: Some(kind),
                    content: HistoryContentPayload::Text(i.to_string()),
                    timestamp: i64::try_from(i).expect("small fixture"),
                    ..HistoryItemPayload::default()
                },
            )
        })
        .collect();
    for target in 1..=rows.len() {
        let mut before = None;
        let mut ids = Vec::new();
        loop {
            let result = page(rows.clone(), before, target, false).expect("page");
            let mut chunk: Vec<_> = result.items.iter().map(|row| row.timestamp).collect();
            assert_ne!(chunk, [] as [i64; 0]);
            chunk.append(&mut ids);
            ids = chunk;
            assert_eq!(result.has_more, result.next.is_some());
            let Some(next) = result.next else { break };
            let next = next
                .strip_prefix("turn_")
                .and_then(|n| n.parse::<u64>().ok())
                .expect("numbered turn");
            assert!(before.is_none_or(|older| next < older));
            before = Some(next);
        }
        assert_eq!(ids, (0..10).collect::<Vec<_>>());
    }
}
