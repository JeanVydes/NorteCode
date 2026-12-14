//! A chunk's foreground decision and append must precede the detached snapshot together.
use norte::ToolStream;
use std::sync::{Mutex, PoisonError};

#[derive(Default)]
pub(super) struct Foreground(Mutex<(String, String)>);

impl Foreground {
    pub(super) fn record(
        &self,
        stream: ToolStream,
        text: &str,
        still_foreground: impl FnOnce() -> bool,
    ) -> bool {
        let mut streams = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !still_foreground() {
            return false;
        }
        if matches!(stream, ToolStream::Stderr) {
            streams.1.push_str(text);
        } else {
            streams.0.push_str(text);
        }
        true
    }

    pub(super) fn take(&self) -> String {
        let (stdout, stderr) =
            std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        if stderr.is_empty() {
            stdout
        } else if stdout.is_empty() {
            format!("[stderr]\n{stderr}")
        } else {
            format!("{stdout}\n[stderr]\n{stderr}")
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/service/foreground.rs"]
mod tests;
