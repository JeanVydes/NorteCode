//! Rolling the overview's session buckets up into session usage.

use std::collections::BTreeMap;

use norte_code_wire::{Bucket, Dist};

use super::{SessionUsage, shared_by_buckets};

fn bucket(session: &str, requests: u64, input: u64, read: u64, errors: u64, cost: f64) -> Bucket {
    Bucket {
        key: session.to_owned(),
        requests,
        input_tokens: input,
        cache_read_tokens: read,
        errors,
        cost_usd: cost,
        cost_reported: u64::from(cost > 0.0),
        ..Bucket::default()
    }
}

#[test]
fn every_session_bucket_becomes_one_entry() {
    let usage = shared_by_buckets(&[
        bucket("a", 2, 300, 50, 0, 0.0),
        bucket("b", 1, 100, 50, 0, 0.0),
    ]);
    let a = usage.get("a").expect("session a");
    assert_eq!(a.requests, 2);
    assert_eq!(a.input, 300);
    assert_eq!(b_requests(&usage), 1);
}

fn b_requests(usage: &BTreeMap<String, SessionUsage>) -> u64 {
    usage.get("b").map_or(0, |b| b.requests)
}

#[test]
fn cache_rate_is_the_share_of_prompt_served_from_cache() {
    let usage = SessionUsage {
        input: 200,
        cache_read: 50,
        ..SessionUsage::default()
    };
    assert!((usage.cache_rate() - 25.0).abs() < f64::EPSILON);
    assert_eq!(SessionUsage::default().cache_rate(), 0.0);
}

#[test]
fn errors_cost_and_duration_come_from_the_bucket() {
    let mut failed = bucket("a", 2, 10, 0, 1, 0.25);
    failed.dist.insert(
        "duration_ms".to_owned(),
        Dist {
            n: 2,
            sum: 900.0,
            ..Dist::default()
        },
    );
    let usage = shared_by_buckets(&[failed]);
    let a = usage.get("a").expect("session a");
    assert_eq!(a.errors, 1);
    assert_eq!(a.cost, 0.25);
    assert!(a.has_cost);
    assert_eq!(a.duration_ms, 900);
}
