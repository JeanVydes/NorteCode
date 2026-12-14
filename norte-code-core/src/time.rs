//! The clock the service reads.

/// Milliseconds since the Unix epoch, saturating at the end of the range.
///
/// A clock before the epoch reads as zero rather than as a negative time:
/// every timestamp the service stores is a moment after it started.
#[must_use]
pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}
