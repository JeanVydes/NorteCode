use norte_code_protocol::request_record::{RequestRecord, RequestStatus};
use norte_code_wire::TelemetryWindow;

use super::compute;

fn request(
    id: &str,
    status: RequestStatus,
    duration_ms: u64,
    first_token_ms: Option<u64>,
) -> RequestRecord {
    RequestRecord {
        id: id.to_owned(),
        session: "session".to_owned(),
        norte_session: "norte-session".to_owned(),
        turn: 1,
        provider: "provider".to_owned(),
        model: "model".to_owned(),
        endpoint: None,
        started_at: chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("valid timestamp"),
        duration_ms,
        first_token_ms,
        first_text_ms: first_token_ms,
        last_token_ms: first_token_ms,
        http_status: None,
        retry_count: None,
        stream_chunk_count: None,
        max_inter_chunk_gap_ms: None,
        resolved_model: None,
        input_tokens: None,
        output_tokens: None,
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
        metadata: serde_json::Value::Null,
        cost_usd: None,
        finish_reason: None,
        status,
        error: None,
        error_kind: None,
        retry_after_ms: None,
    }
}

fn overview(rows: &[RequestRecord]) -> norte_code_wire::TelemetryOverview {
    compute(rows, TelemetryWindow::All, 10, "generated".to_owned())
}

#[test]
fn time_series_latency_uses_successful_paired_samples_only() {
    let mut valid = request("valid", RequestStatus::Ok, 1_000, Some(200));
    valid.input_tokens = Some(10);
    let mut no_first_output = request("no-output", RequestStatus::Ok, 4_000, None);
    no_first_output.input_tokens = Some(20);
    let mut failed = request("failed", RequestStatus::Error, 5, Some(0));
    failed.input_tokens = Some(30);
    let mut rebuilt = request("rebuilt", RequestStatus::Reconstructed, 0, None);
    rebuilt.input_tokens = Some(40);

    let result = overview(&[valid, no_first_output, failed, rebuilt]);
    let hour = result.hourly.first().expect("hour bucket");

    assert_eq!(hour.requests, 4);
    assert_eq!(hour.input, 100);
    assert_eq!(hour.ttft_n, 1);
    assert_eq!(hour.duration_n, 1);
    assert_eq!(hour.ttft_avg_ms, 200.0);
    assert_eq!(hour.duration_avg_ms, 1_000.0);
    assert_eq!(hour.usage_coverage.input, 4);
}

#[test]
fn cache_write_distribution_distinguishes_reported_zero_from_missing() {
    let mut reported_zero = request("zero", RequestStatus::Ok, 1_000, Some(100));
    reported_zero.input_tokens = Some(1_000);
    reported_zero.cache_read_tokens = Some(900);
    reported_zero.cache_write_tokens = Some(0);
    let mut omitted = request("omitted", RequestStatus::Ok, 1_000, Some(100));
    omitted.input_tokens = Some(1_000);
    omitted.cache_read_tokens = Some(900);

    let result = overview(&[reported_zero, omitted]);
    let summary = &result.summary;

    assert_eq!(
        summary.dist.get("cache_write").expect("reported field").n,
        1
    );
    assert_eq!(
        summary
            .dist
            .get("cache_write")
            .expect("reported field")
            .mean,
        0.0
    );
    assert_eq!(
        summary.dist.get("cache_hit_pct").expect("cache ratio").mean,
        90.0
    );
    assert_eq!(summary.usage_coverage.cache_write, 1);
}

#[test]
fn invalid_ttft_and_cache_overcount_do_not_create_impossible_rates() {
    let mut row = request("invalid", RequestStatus::Ok, 100, Some(200));
    row.input_tokens = Some(10);
    row.cache_read_tokens = Some(20);

    let result = overview(&[row]);
    let bucket = result.providers.first().expect("provider bucket");

    assert!(!bucket.dist.contains_key("ttft_duration_pct"));
    assert!(!bucket.dist.contains_key("ttft_ms"));
    assert!(!bucket.dist.contains_key("uncached_input"));
    assert!(!bucket.dist.contains_key("cache_hit_pct"));
}
