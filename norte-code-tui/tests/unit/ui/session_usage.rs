use super::*;
use crate::session_state::UsageSnapshot;
use norte_code_wire::usage::{UsageCost, UsageExtra, UsageTotal};

fn rows(active: &str, amount: Option<f64>, unpriced: Option<u64>) -> Vec<Field> {
    let total = UsageTotal {
        cost: amount.map(|amount| UsageCost {
            currency: "EUR".into(),
            amount,
        }),
        extra: UsageExtra {
            requests: Some(3),
            unpriced_requests: unpriced,
        },
        ..UsageTotal::default()
    };
    scoped_fields(
        &SessionSummary {
            session_id: "one".into(),
            ..SessionSummary::default()
        },
        Some(active),
        &UsageSnapshot::Loaded(total),
    )
}

#[test]
fn snapshot_does_not_turn_unpriced_requests_into_zero_or_a_fleet_total() {
    let absent = rows("one", None, Some(3));
    assert!(absent.contains(&Field::new("cost", "unknown")));
    assert!(absent.contains(&Field::new("unpriced", "3")));
    let free = rows("one", Some(0.0), Some(0));
    assert!(free.contains(&Field::new("cost", "EUR 0")));
    let mixed = rows("one", Some(0.00001), Some(1));
    assert!(mixed.contains(&Field::new("subtotal", "EUR 0.00001")));
    assert!(mixed.contains(&Field::new("unpriced", "1")));
    assert!(mixed.iter().all(|f| f.label != "cost"));
    assert!(rows("one", Some(1.0), None).contains(&Field::new("unpriced", "unknown")));
    assert!(
        rows("two", Some(1.0), Some(0))
            .iter()
            .all(|f| !f.value.contains("EUR"))
    );
}
