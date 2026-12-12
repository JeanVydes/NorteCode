//! The strategy uses actual provider totals only; thresholds are not estimates.
use norte_code_extension_context_compaction::ContextCompaction;
use norte_code_plugin_api::{SessionExtension, context_projection::ContextPressure};

#[test]
fn no_measurement_or_window_never_selects_automatic_compaction() {
    let policy = ContextCompaction
        .context_strategy()
        .expect("registered strategy");
    for (usage, window, expected) in [
        (None, Some(1000), false),
        (Some(1000), None, false),
        (Some(0), Some(0), false),
        (Some(749), Some(1000), false),
        (Some(750), Some(1000), true),
        (Some(751), Some(1000), true),
    ] {
        let pressure = ContextPressure {
            reported_tokens: usage,
            max_context: window,
            threshold: 0.75,
            keep_recent: 1,
        };
        assert_eq!(policy.needed(pressure), expected);
    }
}
