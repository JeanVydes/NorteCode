//! The replay journal port: the frames a client missed while detached.
//!
//! A backend keeps them however it can (a file per session, a table, memory),
//! and an attach reads the window it asks for. The port speaks the RAEP
//! envelope itself, so a frame is stored as the frame a client will decode and
//! no second shape of it exists.

use async_trait::async_trait;
use raep_types::Envelope;
use serde_json::Value;
use thiserror::Error;

/// One recorded frame, scoped to the session it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayFrame {
    /// The session it belongs to.
    pub session: String,
    /// The frame itself, with the sequence it was sent under.
    pub envelope: Envelope<Value>,
}

impl ReplayFrame {
    /// The frame's sequence, when it carries one.
    #[must_use]
    pub fn seq(&self) -> Option<u64> {
        self.envelope.seq
    }
}

/// What an attach gets back for a `resume_from_seq`.
#[derive(Debug, Default)]
pub struct ReplayWindow {
    /// Frames strictly after the requested sequence, oldest first.
    pub frames: Vec<ReplayFrame>,
    /// The window's bounds and whether older frames are no longer retained.
    pub meta: norte_code_wire::ReplayMeta,
}

/// A failure while reading or writing the replay journal.
#[derive(Debug, Error)]
pub enum ReplayError {
    /// The journal could not be read or written.
    #[error("replay failed: {0}")]
    Backend(String),
    /// A frame could not be encoded.
    #[error("replay frame is not serializable: {0}")]
    Encoding(#[from] serde_json::Error),
}

/// Durable storage for the frames a client can resume from.
#[async_trait]
pub trait ReplayJournal: Send + Sync {
    /// Records one frame, trimming the session's log when it outgrows its cap.
    ///
    /// A frame with no session is not recorded.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError`] when the frame cannot be written.
    async fn append(&self, frame: &ReplayFrame) -> Result<(), ReplayError>;

    /// Reads the frames a session keeps after `after`.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError`] when the journal fails in a way the caller
    /// cannot recover from by reloading.
    async fn after(&self, session: &str, after: u64) -> Result<ReplayWindow, ReplayError> {
        self.after_bounded(session, after, std::num::NonZeroUsize::MAX)
            .await
    }

    /// Return at most `limit` retained frames strictly after the cursor, oldest first.
    /// Resume from the last returned sequence; lack of a full page is not a retention gap.
    /// `meta.truncated` signals unavailable earlier frames, not that this page is full.
    /// Store implementations bound result materialization before collecting; a backend
    /// verifying the entire log may still inspect individual records beyond this window.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError`] on storage, integrity, or decoding failure.
    async fn after_bounded(
        &self,
        session: &str,
        after: u64,
        limit: std::num::NonZeroUsize,
    ) -> Result<ReplayWindow, ReplayError>;

    /// The last sequence the journal holds for a session, if it has one.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError`] when the journal cannot be read.
    async fn last_seq(&self, session: &str) -> Result<Option<u64>, ReplayError>;

    /// The frames and bytes the journal currently holds, across sessions.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError`] when the journal cannot be measured.
    async fn total(&self) -> Result<(u64, u64), ReplayError>;

    /// Deletes a session's log, when the session is gone.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError`] when the log cannot be removed.
    async fn remove(&self, session: &str) -> Result<(), ReplayError>;

    /// Removes every session's log, keeping unrelated files nearby.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError`] when the logs cannot be removed.
    async fn clear(&self) -> Result<(), ReplayError>;
}
