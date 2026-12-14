//! Supporting geometry and formatting for the parent view.
use super::LeaderboardGroup;
pub(super) fn metric_tabs() -> [(u16, &'static str, LeaderboardGroup); 8] {
    [
        (1, "1 req", LeaderboardGroup::Usage),
        (7, "2 in", LeaderboardGroup::Input),
        (12, "3 out", LeaderboardGroup::Output),
        (18, "4 cost", LeaderboardGroup::Cost),
        (25, "5 latency", LeaderboardGroup::Latency),
        (35, "6 first", LeaderboardGroup::FirstOutput),
        (43, "7 text", LeaderboardGroup::FirstText),
        (50, "8 cache", LeaderboardGroup::CacheRate),
    ]
}

pub(super) fn metric_at_column(column: u16) -> Option<LeaderboardGroup> {
    metric_tabs().into_iter().find_map(|(start, label, group)| {
        (column >= start
            && column < start.saturating_add(u16::try_from(label.len()).unwrap_or(u16::MAX)))
        .then_some(group)
    })
}

pub(super) fn metric_value_label(
    group: LeaderboardGroup,
    row: &crate::leaderboard::LeaderboardRow,
) -> String {
    if row.metric_samples == 0 {
        return "n/a".to_owned();
    }
    match group {
        LeaderboardGroup::Cost => format!("${:.4}", row.metric_value),
        LeaderboardGroup::Latency | LeaderboardGroup::FirstOutput | LeaderboardGroup::FirstText => {
            format!("{:.0} ms", row.metric_value)
        }
        LeaderboardGroup::CacheRate => format!("{:.1}%", row.metric_value * 100.0),
        _ => format!("{:.0}", row.metric_value),
    }
}
