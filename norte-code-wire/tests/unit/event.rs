use super::{CanonicalEvent, CatalogKind};

#[test]
fn the_tag_and_its_kind_decode_together() {
    let payload = serde_json::json!({"event": "agent_catalog", "kind": "providers", "entries": []});
    assert_eq!(
        CanonicalEvent::decode(&payload),
        Some(CanonicalEvent::AgentCatalog {
            kind: CatalogKind::Providers
        })
    );
    assert!(CanonicalEvent::catalog_providers().matches(&payload));
    assert!(!CanonicalEvent::agent_models().matches(&payload));
}

#[test]
fn a_tagged_event_ignores_the_rest_of_its_body() {
    let payload = serde_json::json!({"event": "token_delta", "turn": 3, "delta": "hi"});
    assert_eq!(
        CanonicalEvent::decode(&payload),
        Some(CanonicalEvent::TokenDelta)
    );
}

#[test]
fn a_tag_this_build_does_not_know_is_none() {
    let payload = serde_json::json!({"event": "something_new"});
    assert_eq!(CanonicalEvent::decode(&payload), None);
}

#[test]
fn raep_event_tags_include_session_attachment_and_phase_updates() {
    for (payload, expected) in [
        (
            serde_json::json!({"event": "attachment_state", "mode": "observer"}),
            CanonicalEvent::AttachmentState,
        ),
        (
            serde_json::json!({"event": "session_phase_changed", "phase": "running"}),
            CanonicalEvent::SessionPhaseChanged,
        ),
    ] {
        assert_eq!(CanonicalEvent::decode(&payload), Some(expected));
    }
}
