//! Exercise the policy independently of a host, model or native package.
use norte_code_extension_context_recall::select;
use norte_code_plugin_api::{
    HistoryContentPayload, HistoryItemPayload,
    context_projection::{ContextPartId, ContextRevision, ScopedContextSnapshot},
};

fn snapshot() -> ScopedContextSnapshot {
    let record = |id: &str, turn: &str, text: String| HistoryItemPayload {
        id: Some(id.into()),
        turn_id: Some(turn.into()),
        content: HistoryContentPayload::Text(text),
        ..Default::default()
    };
    let target = |id: &str| ContextPartId {
        node: id.parse().expect("test node"),
        part: 0,
    };
    ScopedContextSnapshot {
        source: ContextRevision("0".repeat(64).parse().expect("test digest")),
        active_revision: 1,
        items: vec![
            record(
                "private",
                "old",
                "match secret not in eligible slots".into(),
            ),
            record(
                "match",
                "old",
                format!("{}needle🦀{}", "é".repeat(250), "終".repeat(250)),
            ),
            record("irrelevant", "old", "different detail ".repeat(40)),
            record("latest", "current", "needle in latest turn".into()),
        ],
        editable: [
            (
                "match".into(),
                target("00000000-0000-4000-8000-000000000001"),
            ),
            (
                "irrelevant".into(),
                target("00000000-0000-4000-8000-000000000002"),
            ),
            (
                "latest".into(),
                target("00000000-0000-4000-8000-000000000003"),
            ),
        ]
        .into(),
    }
}

#[test]
fn recovers_bounded_unicode_excerpt_and_skips_protected_or_current_turn() {
    let snapshot = snapshot();
    let edits = select(&snapshot, "needle🦀").unwrap().unwrap();
    assert_eq!(edits.as_slice().len(), 2);
    let [e, mask] = edits.as_slice() else {
        unreachable!()
    };
    assert_eq!(e.target, snapshot.editable["match"]);
    assert!(e.replacement.starts_with("… ") && e.replacement.ends_with(" …"));
    assert!(e.replacement.contains("needle🦀"));
    assert!(e.replacement.len() < 500);
    assert_eq!(mask.target, snapshot.editable["irrelevant"]);
    assert!(!mask.replacement.contains("different detail"));
}

#[test]
fn no_match_in_eligible_past_data_never_installs_a_mask() {
    let snapshot = snapshot();
    for q in ["not present", "match secret", "needle in latest turn"] {
        assert!(select(&snapshot, q).unwrap().is_none());
    }
    assert!(select(&snapshot, "  ").is_err());
    assert!(select(&snapshot, &"a".repeat(129)).is_err());
}
