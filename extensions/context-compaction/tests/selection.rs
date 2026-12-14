//! Independent public-API policy tests for immutable history and correlated observations.
use norte_code_extension_context_compaction::{CannotPrepare, ObservationPolicy, prepare};
use norte_code_plugin_api::{
    HistoryContentPayload, HistoryItemKind, HistoryItemPayload, MessageRole,
};
use std::num::NonZeroUsize;

fn row(
    id: &str,
    turn: &str,
    kind: HistoryItemKind,
    role: MessageRole,
    text: &str,
    call: Option<&str>,
) -> HistoryItemPayload {
    HistoryItemPayload {
        id: Some(id.into()),
        turn_id: Some(turn.into()),
        role: Some(role),
        kind: Some(kind),
        content: HistoryContentPayload::Text(text.into()),
        call_id: call.map(str::to_owned),
        ..Default::default()
    }
}

#[test]
fn proposals_keep_correlation_and_the_original_snapshot_without_claiming_token_counts() {
    let output = "é🌎".repeat(100);
    let rows = [
        row(
            "1",
            "previous",
            HistoryItemKind::ToolCall,
            MessageRole::Assistant,
            "tool call",
            Some("call"),
        ),
        row(
            "2",
            "previous",
            HistoryItemKind::ToolResult,
            MessageRole::Tool,
            &output,
            Some("call"),
        ),
        row(
            "3",
            "current",
            HistoryItemKind::User,
            MessageRole::User,
            "keep this final request",
            None,
        ),
    ];
    let recent = NonZeroUsize::MIN;
    let original =
        prepare(&rows, ObservationPolicy::Mask, usize::MAX, recent).expect("within budget");
    assert_eq!(
        original.edits,
        [] as [norte_code_extension_context_compaction::TextEdit<'_>; 0]
    );
    let mask = prepare(&rows, ObservationPolicy::Mask, 100, recent).expect("can reduce");
    let excerpt = prepare(
        &rows,
        ObservationPolicy::Excerpt(NonZeroUsize::new(4).expect("positive")),
        100,
        recent,
    )
    .expect("can reduce");
    assert_eq!(mask.before, original.before);
    assert!(mask.after < excerpt.after && excerpt.after <= 100);
    assert_eq!((mask.edits[0].part, mask.edits[0].call), ("2", "call"));
    assert!(excerpt.edits[0].text.starts_with("é…"));
    assert!(matches!(&rows[1].content,HistoryContentPayload::Text(s) if s==&output));
    assert!(matches!(
        prepare(&rows, ObservationPolicy::Mask, 0, recent),
        Err(CannotPrepare::ProtectedBytes { .. })
    ));
}

#[test]
fn ambiguous_or_unpaired_output_and_protected_roles_are_not_editable() {
    let large = "marker".repeat(30);
    let mut rows = vec![
        row(
            "past",
            "old",
            HistoryItemKind::ToolResult,
            MessageRole::Tool,
            &large,
            Some("late"),
        ),
        row(
            "call",
            "old",
            HistoryItemKind::ToolCall,
            MessageRole::Assistant,
            "call",
            Some("late"),
        ),
        row(
            "private",
            "old",
            HistoryItemKind::ToolResult,
            MessageRole::Developer,
            &large,
            Some("late"),
        ),
        row(
            "new",
            "new",
            HistoryItemKind::User,
            MessageRole::User,
            "in progress",
            None,
        ),
    ];
    assert!(matches!(
        prepare(&rows, ObservationPolicy::Mask, 100, NonZeroUsize::MIN),
        Err(CannotPrepare::ProtectedBytes { .. })
    ));
    rows.push(rows[0].clone());
    assert_eq!(
        prepare(&rows, ObservationPolicy::Mask, 100, NonZeroUsize::MIN)
            .expect_err("ambiguous duplicate"),
        CannotPrepare::AmbiguousIdentity
    );
}

#[test]
fn empty_identifiers_neither_establish_correlation_nor_displace_recent_turns() {
    let output = "visible".repeat(30);
    for (turn, call, latest) in [("", "id", "new"), ("old", "", "new"), ("old", "id", "")] {
        let rows = [
            row(
                "1",
                turn,
                HistoryItemKind::ToolCall,
                MessageRole::Assistant,
                "call",
                Some(call),
            ),
            row(
                "2",
                turn,
                HistoryItemKind::ToolResult,
                MessageRole::Tool,
                &output,
                Some(call),
            ),
            row(
                "3",
                latest,
                HistoryItemKind::User,
                MessageRole::User,
                "input",
                None,
            ),
        ];
        assert!(matches!(
            prepare(&rows, ObservationPolicy::Mask, 100, NonZeroUsize::MIN),
            Err(CannotPrepare::ProtectedBytes { .. })
        ));
    }
}
