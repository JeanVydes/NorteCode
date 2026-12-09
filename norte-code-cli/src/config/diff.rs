//! Human-readable line changes for a configuration edit.
use crate::output;

/// The lines that changed, marked with their sign.
pub(super) fn diff(before: &str, after: &str) -> Vec<String> {
    let before: Vec<&str> = before.lines().collect();
    let after: Vec<&str> = after.lines().collect();
    let common_start = before
        .iter()
        .zip(&after)
        .take_while(|(left, right)| left == right)
        .count();
    let common_end = before
        .iter()
        .rev()
        .zip(after.iter().rev())
        .take(before.len().min(after.len()).saturating_sub(common_start))
        .take_while(|(left, right)| left == right)
        .count();
    let mut lines = Vec::new();
    for line in before
        .iter()
        .take(before.len().saturating_sub(common_end))
        .skip(common_start)
    {
        lines.push(format!("{} {line}", output::red("-")));
    }
    for line in after
        .iter()
        .take(after.len().saturating_sub(common_end))
        .skip(common_start)
    {
        lines.push(format!("{} {line}", output::ok("+")));
    }
    lines
}
