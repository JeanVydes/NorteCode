//! Shaping the overview's series into chart data.

use norte_code_wire::{SeriesBucket, TelemetryOverview};

use super::{ChartInterval, MAX_CHART_BUCKETS, chart_window, series};

fn bucket(
    stamp: &str,
    requests: u64,
    cost: f64,
    input: u64,
    output: u64,
    read: u64,
) -> SeriesBucket {
    SeriesBucket {
        bucket: stamp.to_owned(),
        requests,
        input,
        output,
        cache_read: read,
        cost,
        ..SeriesBucket::default()
    }
}

fn overview(buckets: Vec<SeriesBucket>) -> TelemetryOverview {
    TelemetryOverview {
        hourly: buckets,
        ..TelemetryOverview::default()
    }
}

#[test]
fn buckets_keep_their_order_and_requests_add_up() {
    let data = overview(vec![
        bucket("2026-11-19T10:00", 2, 1.0, 10, 5, 0),
        bucket("2026-11-19T10:01", 1, 2.0, 20, 5, 0),
    ]);
    let result = series(Some(&data), ChartInterval::Hour);
    assert_eq!(result.buckets.len(), 2);
    assert_eq!(result.buckets[0].0, "2026-11-19T10:00");
    assert_eq!(result.buckets[0].1.requests, 2);
    assert_eq!(result.buckets[1].0, "2026-11-19T10:01");
}

#[test]
fn cost_candles_track_cumulative_spend() {
    let data = overview(vec![
        bucket("2026-11-19T10:00", 1, 1.0, 0, 0, 0),
        bucket("2026-11-19T10:01", 1, 2.5, 0, 0, 0),
    ]);
    let result = series(Some(&data), ChartInterval::Hour);
    assert_eq!(result.cost.len(), 2);
    assert_eq!((result.cost[0].open, result.cost[0].close), (0.0, 1.0));
    assert_eq!((result.cost[1].open, result.cost[1].close), (1.0, 3.5));
    assert_eq!(result.cost[1].volume, 1.0);
}

#[test]
fn token_directions_and_cache_rate_are_separate_series() {
    let data = overview(vec![
        bucket("2026-11-19T10:00", 1, 0.0, 100, 20, 50),
        bucket("2026-11-19T10:01", 1, 0.0, 100, 20, 0),
    ]);
    let result = series(Some(&data), ChartInterval::Hour);
    assert_eq!(result.input, vec![100.0, 100.0]);
    assert_eq!(result.output, vec![20.0, 20.0]);
    assert_eq!(result.cache[0], Some(50.0));
    assert_eq!(result.cache[1], Some(0.0));
}

#[test]
fn latency_and_first_output_come_from_the_bucket_averages() {
    let mut first = bucket("2026-11-19T10:00", 2, 0.0, 10, 2, 0);
    first.duration_avg_ms = 300.0;
    first.duration_n = 2;
    first.ttft_avg_ms = 80.0;
    first.ttft_n = 2;
    let result = series(Some(&overview(vec![first])), ChartInterval::Hour);
    assert_eq!(result.latency, vec![Some(300.0)]);
    assert_eq!(result.first_output, vec![Some(80.0)]);
}

#[test]
fn an_empty_overview_has_no_buckets() {
    let result = series(Some(&TelemetryOverview::default()), ChartInterval::Hour);
    assert_eq!(result.buckets, Vec::new());
    assert_eq!(result.cost, Vec::new());
}

#[test]
fn the_series_downsamples_the_full_history_to_the_chart_limit() {
    let buckets = (0..MAX_CHART_BUCKETS + 10)
        .map(|minute| {
            bucket(
                &format!("2026-11-19T{:02}:{:02}", minute / 60, minute % 60),
                1,
                1.0,
                1,
                1,
                0,
            )
        })
        .collect();
    let result = series(Some(&overview(buckets)), ChartInterval::Hour);
    let requests: u64 = result
        .buckets
        .iter()
        .map(|(_, bucket)| bucket.requests)
        .sum();

    assert_eq!(result.buckets.len(), MAX_CHART_BUCKETS);
    assert_eq!(result.cost.len(), MAX_CHART_BUCKETS);
    assert_eq!(result.buckets[0].0, "2026-11-19T00:00");
    assert_eq!(result.buckets.last().unwrap().0, "2026-11-19T04:09");
    assert_eq!(
        usize::try_from(requests).expect("request count fits"),
        MAX_CHART_BUCKETS + 10
    );
}

#[test]
fn the_day_interval_reads_the_daily_series() {
    let data = TelemetryOverview {
        hourly: vec![bucket("2026-11-19T10:00", 5, 1.0, 1, 1, 0)],
        daily: vec![bucket("2026-11-19", 7, 2.0, 2, 2, 0)],
        ..TelemetryOverview::default()
    };
    assert_eq!(series(Some(&data), ChartInterval::Hour).buckets.len(), 1);
    assert_eq!(series(Some(&data), ChartInterval::Day).buckets.len(), 1);
    assert_eq!(
        series(Some(&data), ChartInterval::Day).buckets[0]
            .1
            .requests,
        7
    );
}

#[test]
fn chart_window_clamps_and_scrolls() {
    assert_eq!(chart_window(0, 1.0, 40, 0), (0, 0));
    let (start, end) = chart_window(10, 1.0, 40, 0);
    assert!(end >= start);
    assert!(end <= 10);
    let (start2, end2) = chart_window(10, 1.0, 40, 3);
    assert!(end2 <= 7);
    assert!(start2 <= end2);
}
