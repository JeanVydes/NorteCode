use chrono::Utc;
use norte::Usage;
use norte::id::Digest;
use norte_code_protocol::request_record::{RequestRecord, RequestStatus};

use super::{Stats, accumulate_usage, take_for_message};

fn pending(id: &str, digest: Digest, input_tokens: u64) -> RequestRecord {
    RequestRecord {
        id: id.to_owned(),
        session: "session".to_owned(),
        norte_session: "norte-session".to_owned(),
        turn: 1,
        provider: "provider".to_owned(),
        model: "model".to_owned(),
        endpoint: None,
        started_at: Utc::now(),
        duration_ms: 1_000,
        first_token_ms: Some(100),
        first_text_ms: Some(100),
        last_token_ms: Some(900),
        http_status: Some(200),
        retry_count: Some(0),
        stream_chunk_count: Some(2),
        max_inter_chunk_gap_ms: Some(800),
        resolved_model: None,
        input_tokens: Some(input_tokens),
        output_tokens: Some(10),
        reasoning_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        estimated_input_tokens: None,
        cache_hit: false,
        tool_calls: Vec::new(),
        reasoning: None,
        sandbox: false,
        sandbox_network: false,
        params: serde_json::Value::Null,
        extensions: serde_json::Value::Null,
        metadata: serde_json::json!({"request_digest": digest.to_string()}),
        cost_usd: None,
        finish_reason: None,
        status: RequestStatus::Ok,
        error: None,
        error_kind: None,
        retry_after_ms: None,
    }
}

#[test]
fn provider_counters_saturate_instead_of_overflowing() {
    let mut stats = Stats {
        requests: u64::MAX,
        input_tokens: u64::MAX,
        output_tokens: u64::MAX,
        cache_read_tokens: u64::MAX,
        cache_write_tokens: u64::MAX,
        ..Stats::default()
    };
    let mut usage = Usage::default();
    usage.input_tokens = Some(u64::MAX);
    usage.output_tokens = Some(u64::MAX);
    usage.cache_read_tokens = Some(u64::MAX);
    usage.cache_write_tokens = Some(u64::MAX);

    accumulate_usage(&mut stats, &usage);

    assert_eq!(stats.requests, u64::MAX);
    assert_eq!(stats.input_tokens, u64::MAX);
    assert_eq!(stats.output_tokens, u64::MAX);
    assert_eq!(stats.cache_read_tokens, u64::MAX);
    assert_eq!(stats.cache_write_tokens, u64::MAX);
}

#[test]
fn request_matching_uses_digest_when_input_counts_are_equal() {
    let first_digest = Digest::of(b"first request");
    let second_digest = Digest::of(b"second request");
    let mut pending = std::collections::VecDeque::from([
        pending("first", first_digest, 100),
        pending("second", second_digest, 100),
    ]);

    let matched = take_for_message(&mut pending, Some(second_digest)).expect("matching request");

    assert_eq!(matched.id, "second");
    assert_eq!(pending.len(), 1);
    assert_eq!(
        pending.front().map(|record| record.id.as_str()),
        Some("first")
    );
}

#[test]
fn request_matching_does_not_consume_a_different_digest() {
    let digest = Digest::of(b"request");
    let mut pending = std::collections::VecDeque::from([pending("request", digest, 100)]);

    assert!(take_for_message(&mut pending, Some(Digest::of(b"other request"))).is_none());
    assert_eq!(pending.len(), 1);
}
