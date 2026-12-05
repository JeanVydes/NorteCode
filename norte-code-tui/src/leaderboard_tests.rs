//! Rankings reflect the shared overview and the selected tab.

use std::collections::BTreeMap;

use norte_code_wire::{Bucket, Dist};

use super::{Leaderboard, LeaderboardGroup, LeaderboardSubject};

/// One bucket with the counters and distributions a ranking reads.
#[allow(clippy::too_many_arguments, clippy::cast_precision_loss)]
fn bucket(
    key: &str,
    requests: u64,
    turns: u64,
    input: u64,
    output: u64,
    cost: f64,
    duration: Option<f64>,
    ttft: Option<f64>,
) -> Bucket {
    let mut dist = BTreeMap::new();
    if let Some(duration) = duration {
        dist.insert(
            "duration_ms".to_owned(),
            Dist {
                n: requests,
                mean: duration,
                ..Dist::default()
            },
        );
    }
    if let Some(ttft) = ttft {
        dist.insert(
            "ttft_ms".to_owned(),
            Dist {
                n: requests,
                mean: ttft,
                ..Dist::default()
            },
        );
    }
    if input > 0 {
        dist.insert(
            "input".to_owned(),
            Dist {
                n: requests,
                mean: input as f64,
                ..Dist::default()
            },
        );
        dist.insert(
            "cache_hit_pct".to_owned(),
            Dist {
                n: requests,
                mean: 50.0,
                ..Dist::default()
            },
        );
    }
    if output > 0 {
        dist.insert(
            "output".to_owned(),
            Dist {
                n: requests,
                mean: output as f64,
                ..Dist::default()
            },
        );
    }
    Bucket {
        key: key.to_owned(),
        requests,
        turns,
        input_tokens: input,
        output_tokens: output,
        cost_usd: cost,
        dist,
        ..Bucket::default()
    }
}

#[test]
fn model_usage_ranks_by_requests() {
    let buckets = vec![
        bucket("small", 2, 2, 20, 4, 0.2, None, None),
        bucket("large", 1, 1, 100, 50, 1.0, None, None),
    ];

    let board =
        Leaderboard::from_buckets(&buckets, LeaderboardGroup::Usage, LeaderboardSubject::Model);

    assert_eq!(board.rows[0].name, "small");
    assert_eq!(board.rows[0].requests, 2);
    assert_eq!(board.rows[0].turns, 2);
}

#[test]
fn session_usage_combines_input_and_output_tokens() {
    let buckets = vec![
        bucket("few", 1, 1, 10, 10, 0.1, None, None),
        bucket("many", 2, 1, 200, 2, 0.0, None, None),
    ];

    let board = Leaderboard::from_buckets(
        &buckets,
        LeaderboardGroup::Usage,
        LeaderboardSubject::Session,
    );

    assert_eq!(board.rows[0].name, "many");
    assert_eq!(board.rows[0].input_tokens, 200);
    assert_eq!(board.rows[0].output_tokens, 2);
    assert_eq!(board.rows[0].turns, 1);
}

#[test]
fn provider_cost_sums_every_model() {
    let buckets = vec![
        bucket("cheap", 2, 2, 0, 0, 0.3, None, None),
        bucket("dear", 1, 1, 0, 0, 1.5, None, None),
    ];

    let board = Leaderboard::from_buckets(
        &buckets,
        LeaderboardGroup::Cost,
        LeaderboardSubject::Provider,
    );

    assert_eq!(board.rows[0].name, "dear");
    assert_eq!(board.rows[0].cost_usd, 1.5);
    assert_eq!(board.rows[1].name, "cheap");
    assert!((board.rows[1].cost_usd - 0.3).abs() < 1e-9);
}

#[test]
fn latency_ranking_uses_measured_samples_and_puts_unknowns_last() {
    let buckets = vec![
        bucket("slow", 1, 1, 10, 2, 0.0, Some(400.0), None),
        bucket("fast", 1, 1, 10, 2, 0.0, Some(120.0), None),
        bucket("unknown", 1, 1, 10, 2, 0.0, None, None),
    ];

    let board = Leaderboard::from_buckets(
        &buckets,
        LeaderboardGroup::Latency,
        LeaderboardSubject::Model,
    );

    assert_eq!(board.rows[0].name, "fast");
    assert_eq!(board.rows[0].metric_value, 120.0);
    assert_eq!(board.rows[2].name, "unknown");
    assert_eq!(board.rows[2].metric_samples, 0);
}

#[test]
fn input_and_output_rankings_use_their_own_counters() {
    let buckets = vec![
        bucket("mostly input", 1, 1, 100, 2, 0.0, None, None),
        bucket("mostly output", 1, 1, 3, 80, 0.0, None, None),
    ];
    let input =
        Leaderboard::from_buckets(&buckets, LeaderboardGroup::Input, LeaderboardSubject::Model);
    let output = Leaderboard::from_buckets(
        &buckets,
        LeaderboardGroup::Output,
        LeaderboardSubject::Model,
    );

    assert_eq!(input.rows[0].name, "mostly input");
    assert_eq!(output.rows[0].name, "mostly output");
}

#[test]
fn first_output_ranks_by_ttft() {
    let buckets = vec![
        bucket("late", 1, 1, 10, 2, 0.0, None, Some(900.0)),
        bucket("early", 1, 1, 10, 2, 0.0, None, Some(120.0)),
    ];
    let board = Leaderboard::from_buckets(
        &buckets,
        LeaderboardGroup::FirstOutput,
        LeaderboardSubject::Model,
    );
    assert_eq!(board.rows[0].name, "early");
}

#[test]
fn selection_tabs_cycle_within_their_group() {
    assert_eq!(LeaderboardGroup::Usage.label(), "usage");
    assert_eq!(LeaderboardGroup::Cost.label(), "cost");
    assert_eq!(
        LeaderboardSubject::Model.next(),
        LeaderboardSubject::Provider
    );
    assert_eq!(
        LeaderboardSubject::Session.next(),
        LeaderboardSubject::Model
    );
}
