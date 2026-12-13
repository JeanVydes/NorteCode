use super::*;
use norte::Cancellation;
use std::sync::{Barrier, TryLockError};

#[test]
fn a_chunk_decided_before_detach_is_present_once_in_the_foreground_receipt() {
    let output = Foreground::default();
    let token = Cancellation::new();
    let selected = Barrier::new(2);
    let detached = Barrier::new(2);
    assert!(output.record(ToolStream::Stdout, "first;", || true));
    std::thread::scope(|s| {
        let reader = s.spawn(|| {
            output.record(ToolStream::Stdout, "overlap;", || {
                let foreground = !token.is_cancelled();
                selected.wait();
                detached.wait();
                foreground
            })
        });
        selected.wait();
        token.cancel();
        let snapshot_excluded = matches!(output.0.try_lock(), Err(TryLockError::WouldBlock));
        detached.wait();
        assert!(
            snapshot_excluded,
            "detach may not snapshot a half-decided chunk"
        );
        assert_eq!(output.take(), "first;overlap;");
        assert!(reader.join().unwrap());
    });
    assert!(!output.record(ToolStream::Stdout, "later;", || !token.is_cancelled()));
    assert!(output.take().is_empty());
}
