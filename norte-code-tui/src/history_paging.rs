//! A transcript owns one exclusive backwards cursor. Mouse and keyboard share
//! the same in-flight ticket; a replaced history rejects its old response.
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HistoryQuery {
    pub(crate) before: String,
    serial: u64,
}

#[derive(Default)]
pub(crate) struct OlderPage {
    next: Option<String>,
    pending: Option<HistoryQuery>,
    dispatched: bool,
    feedback: Option<String>,
}

impl OlderPage {
    pub(crate) fn reset(&mut self, next: Option<String>, has_more: bool, empty: bool) {
        *self = Self {
            next: has_more.then_some(next).flatten(),
            feedback: if empty {
                Some("No messages yet".into())
            } else if !has_more {
                Some("Beginning of conversation".into())
            } else {
                None
            },
            ..Self::default()
        };
    }

    pub(crate) fn request(&mut self) {
        static SERIAL: AtomicU64 = AtomicU64::new(1);
        if self.pending.is_none()
            && let Some(before) = self.next.clone()
        {
            self.pending = Some(HistoryQuery {
                before,
                serial: SERIAL.fetch_add(1, Ordering::Relaxed),
            });
            self.dispatched = false;
            self.feedback = Some("Loading earlier messages…".into());
        }
    }

    pub(crate) fn cancel(&mut self) {
        if self.pending.take().is_some() {
            self.feedback = None;
            self.dispatched = false;
        }
    }

    pub(crate) fn dispatch(&mut self) -> Option<HistoryQuery> {
        if self.dispatched {
            return None;
        }
        let ticket = self.pending.clone()?;
        self.dispatched = true;
        Some(ticket)
    }

    pub(crate) fn expects(&self, query: &HistoryQuery) -> bool {
        self.pending.as_ref() == Some(query)
    }

    pub(crate) fn fail(&mut self, query: &HistoryQuery, reason: &str) -> bool {
        if !self.expects(query) {
            return false;
        }
        self.pending = None;
        self.feedback = Some(format!(
            "Earlier messages unavailable · PgUp to retry · {reason}"
        ));
        true
    }

    pub(crate) fn feedback(&self) -> Option<&str> {
        self.feedback.as_deref()
    }
}

impl OlderPage {
    /// Request the previous reading window's upper boundary when moving forward.
    pub(crate) fn request_before(&mut self, before: String) {
        if self.pending.is_some() {
            return;
        }
        let next = self.next.replace(before);
        self.request();
        self.next = next;
    }

    pub(crate) fn ready(&self) -> bool {
        self.pending.is_none()
    }
}
