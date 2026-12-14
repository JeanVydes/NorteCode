//! The strategy uses actual provider totals only; thresholds are not estimates.
use norte_code_extension_context_compaction::ContextCompaction;
use norte_code_plugin_api::{SessionExtension, context_projection::ContextPressure};

#[test]
fn no_measurement_or_window_never_selects_automatic_compaction() {
    let policy = ContextCompaction
        .context_strategy()
        .expect("registered strategy");
    for (usage, window, expected) in [
        (None, Some(1000), false),
        (Some(1000), None, false),
        (Some(0), Some(0), false),
        (Some(749), Some(1000), false),
        (Some(750), Some(1000), true),
        (Some(751), Some(1000), true),
    ] {
        let pressure = ContextPressure {
            reported_tokens: usage,
            max_context: window,
            threshold: 0.75,
            keep_recent: 1,
        };
        assert_eq!(policy.needed(pressure), expected);
    }
}

#[test]
fn automatic_pruning_keeps_one_legal_batch_when_history_has_more_slots()
-> Result<(), Box<dyn std::error::Error>> {
    use norte_code_plugin_api::{
        HistoryContentPayload, HistoryItemKind, HistoryItemPayload, MessageRole,
        context_projection::{
            ContextPartId, ContextRevision, ProjectionEdits, ScopedContextSnapshot,
        },
    };
    let mut snap = ScopedContextSnapshot {
        source: ContextRevision("0".repeat(64).parse()?),
        active_revision: 4,
        items: Vec::new(),
        editable: std::collections::BTreeMap::new(),
    };
    let mut expected = Vec::new();
    for i in 0..=ProjectionEdits::MAX_EDITS.saturating_add(2) {
        let call = format!("call-{i}");
        let recent = i == ProjectionEdits::MAX_EDITS.saturating_add(2);
        for (kind, role, id) in [
            (
                HistoryItemKind::ToolCall,
                MessageRole::Assistant,
                call.clone(),
            ),
            (
                HistoryItemKind::ToolResult,
                MessageRole::Tool,
                format!("result-{i}"),
            ),
        ] {
            snap.items.push(HistoryItemPayload {
                id: Some(id.clone()),
                turn_id: Some(if recent { "latest" } else { "old" }.into()),
                call_id: Some(call.clone()),
                role: Some(role),
                kind: Some(kind),
                content: HistoryContentPayload::Text("visible observation ".repeat(8)),
                ..Default::default()
            });
            if kind == HistoryItemKind::ToolResult && i != 0 {
                let slot = ContextPartId {
                    node: format!("00000000-0000-4000-8000-{i:012x}").parse()?,
                    part: 0,
                };
                snap.editable.insert(id, slot);
                if i <= ProjectionEdits::MAX_EDITS {
                    expected.push(slot);
                }
            }
        }
    }
    let visible = |rows: &[HistoryItemPayload]| {
        rows.iter()
            .map(|row| {
                (
                    row.id.clone(),
                    row.call_id.clone(),
                    row.turn_id.clone(),
                    match &row.content {
                        HistoryContentPayload::Text(text) => text.clone(),
                        HistoryContentPayload::Structured(body) => body.content.clone(),
                    },
                )
            })
            .collect::<Vec<_>>()
    };
    let original = visible(&snap.items);
    let strategy = ContextCompaction
        .context_strategy()
        .ok_or("missing strategy")?;
    let pressure = ContextPressure {
        reported_tokens: Some(1000),
        max_context: Some(1000),
        threshold: 0.8,
        keep_recent: 1,
    };
    assert!(strategy.needed(pressure));
    let edits = strategy
        .project(pressure, &snap)
        .ok_or("entire projection discarded")?;
    assert_eq!(
        edits
            .as_slice()
            .iter()
            .map(|edit| edit.target)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(visible(&snap.items), original);
    Ok(())
}

#[test]
fn automatic_policy_retains_two_turns_beyond_the_two_message_floor()
-> Result<(), Box<dyn std::error::Error>> {
    use norte_code_plugin_api::{
        HistoryContentPayload, HistoryItemKind, HistoryItemPayload, MessageRole,
        context_projection::{ContextPartId, ContextRevision, ScopedContextSnapshot},
    };
    let mut snap = ScopedContextSnapshot {
        source: ContextRevision("0".repeat(64).parse()?),
        active_revision: 0,
        items: Vec::new(),
        editable: std::collections::BTreeMap::new(),
    };
    // Model the host offer: one message per item, with only the final
    // call/result pair inside the two-message protected suffix.
    for (i, turn) in ["old", "middle", "middle", "latest", "latest"]
        .iter()
        .enumerate()
    {
        let call = format!("call-{i}");
        let result = format!("result-{i}");
        for (kind, role, id) in [
            (
                HistoryItemKind::ToolCall,
                MessageRole::Assistant,
                call.clone(),
            ),
            (
                HistoryItemKind::ToolResult,
                MessageRole::Tool,
                result.clone(),
            ),
        ] {
            snap.items.push(HistoryItemPayload {
                id: Some(id),
                turn_id: Some((*turn).into()),
                call_id: Some(call.clone()),
                role: Some(role),
                kind: Some(kind),
                content: HistoryContentPayload::Text("visible observation ".repeat(8)),
                ..Default::default()
            });
        }
        if i != 4 {
            snap.editable.insert(
                result,
                ContextPartId {
                    node: format!("00000000-0000-4000-8000-{i:012x}").parse()?,
                    part: 0,
                },
            );
        }
    }
    let strategy = ContextCompaction
        .context_strategy()
        .ok_or("missing strategy")?;
    let pressure = ContextPressure {
        reported_tokens: Some(1000),
        max_context: Some(1000),
        threshold: 0.8,
        keep_recent: 2,
    };
    // Three offered results are still in the two most recent turns.
    // Only the oldest is reduced, even though all four are editable.
    let edits = strategy
        .project(pressure, &snap)
        .ok_or("old result not reduced")?;
    let [edit] = edits.as_slice() else {
        return Err("unexpected edits to recent turns".into());
    };
    assert_eq!(Some(&edit.target), snap.editable.get("result-0"));
    Ok(())
}
