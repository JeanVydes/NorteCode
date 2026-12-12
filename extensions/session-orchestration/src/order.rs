//! Bounded priorities age at one level per round; ties preserve admission order.
use norte_code_plugin_api::supervision::{ReadyWork, WorkOrdering};
use std::cmp::Reverse;
pub(super) struct AgingPriority;
impl WorkOrdering for AgingPriority {
    fn choose(&self, ready: &[ReadyWork]) -> Option<usize> {
        choose(
            ready
                .iter()
                .map(|work| (work.priority, work.waited, work.admitted)),
        )
    }
}

/// Used by both the host scheduling hook and the plugin's own bounded batch submissions.
/// A caller's preference selects among its proposals only; it never changes the host's quotas.
pub(super) fn choose(candidates: impl Iterator<Item = (u8, u32, u64)>) -> Option<usize> {
    candidates
        .enumerate()
        .max_by_key(|(i, (priority, waited, admitted))| {
            (
                u64::from(*priority).saturating_add(u64::from(*waited)),
                Reverse(*admitted),
                Reverse(*i),
            )
        })
        .map(|(index, _)| index)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn work(priority: u8, admitted: u64, waited: u32) -> ReadyWork {
        ReadyWork {
            priority,
            admitted,
            waited,
        }
    }
    #[test]
    fn age_can_beat_priority_and_equal_scores_keep_the_earliest_candidate() {
        assert_eq!(AgingPriority.choose(&[]), None);
        assert_eq!(
            AgingPriority.choose(&[work(0, 3, 256), work(255, 1, 0)]),
            Some(0)
        );
        assert_eq!(
            AgingPriority.choose(&[work(4, 3, 0), work(0, 2, 4), work(2, 2, 2)]),
            Some(1)
        );
    }
}
