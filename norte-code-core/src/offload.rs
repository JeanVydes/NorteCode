//! Running a blocking operation off the async executor.
//!
//! The file and database adapters are synchronous underneath: they take a lock
//! and read or write a file. Awaiting that work on an executor thread stalls
//! every other task that shares it, which is exactly what the concurrency rules
//! forbid. Every adapter therefore runs its blocking section through
//! [`offload`], so the executor only ever waits.

/// Runs `work` on the blocking pool and awaits its result.
///
/// Dropping the awaiting future abandons confirmation, not the effect: a
/// blocking task which has started may finish after cancellation. Its lock and
/// transaction must cover the complete operation inside the closure. Reconcile
/// an unknown outcome by reading or retrying with the same operation key.
///
/// # Errors
///
/// Returns the error a panicked or cancelled blocking task leaves behind: the
/// caller learns the work did not finish instead of hanging on a task that is
/// gone.
pub async fn offload<T, F>(work: F) -> Result<T, OffloadError>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| OffloadError {
            message: if error.is_panic() {
                "the blocking task panicked".to_owned()
            } else {
                "the blocking task was cancelled".to_owned()
            },
        })
}

/// A blocking task that did not produce its value.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct OffloadError {
    message: String,
}
