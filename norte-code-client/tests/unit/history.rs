//! Stored history can predate the current carrier. This tests only the domain payload.
use super::history_items;

#[test]
fn decodes_history_pages_with_flat_or_nested_content() {
    let payloads = [
        serde_json::json!({
            "items": [{
                "role": "assistant",
                "kind": "assistant",
                "content": "flat history content",
                "turn_id": "turn_1",
                "timestamp": 10
            }],
            "has_more": false
        }),
        serde_json::json!({
            "items": [{
                "id": "0",
                "kind": "assistant",
                "content": {
                    "role": "assistant",
                    "content": "RAEP history content"
                },
                "timestamp": 10
            }],
            "next": null
        }),
    ];

    for (payload, expected) in payloads
        .into_iter()
        .zip(["flat history content", "RAEP history content"])
    {
        let items = history_items(&payload).expect("domain history page");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].content, expected);
    }
}

#[test]
fn decodes_history_origin_as_provenance() {
    let payload = serde_json::json!({
        "items": [{
            "role": "user",
            "kind": "user",
            "content": "a screenshot",
            "timestamp": 10,
            "origin": {"plugin_id": "browser", "call_id": "call_1"}
        }],
        "has_more": false
    });
    let items = history_items(&payload).expect("domain history page");
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].provenance,
        Some(serde_json::json!({"plugin_id":"browser","call_id":"call_1"}))
    );
}
