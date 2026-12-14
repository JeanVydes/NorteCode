use super::*;

fn record(index: u64, input: u64, output: u64, cost: Option<f64>) -> CostRecord {
    CostRecord {
        session: "s".to_owned(),
        turn: 1,
        index,
        model: "p/m".to_owned(),
        input_tokens: Some(input),
        output_tokens: Some(output),
        reasoning_tokens: Some(0),
        cache_read_tokens: None,
        cache_write_tokens: None,
        cost_usd: cost,
        recorded_at: Utc::now(),
    }
}

#[test]
fn a_summary_counts_unreported_requests_beside_the_usd_total() {
    let records = [record(1, 10, 5, Some(0.25)), record(2, 20, 5, None)];
    let summary = summarize(&records);
    assert_eq!(summary.requests, 2);
    assert_eq!(summary.total_tokens(), 40);
    assert!((summary.reported_cost_usd - 0.25).abs() < f64::EPSILON);
    assert_eq!(summary.not_reported, 1);
    assert!(!summary.usd_measurable());
}

#[test]
fn rollups_keep_sessions_turns_and_days_apart() {
    let mut first = record(1, 10, 5, Some(0.1));
    first.recorded_at = "2026-01-02T10:00:00Z".parse().expect("time");
    let mut second = record(2, 20, 5, None);
    second.session = "other".to_owned();
    second.turn = 2;
    second.recorded_at = "2026-01-03T10:00:00Z".parse().expect("time");
    let records = [first, second];
    assert_eq!(by_session(&records).len(), 2);
    assert_eq!(by_turn(&records).len(), 2);
    let days = by_day(&records);
    assert_eq!(days.len(), 2);
    assert_eq!(days["2026-01-02"].requests, 1);
}
