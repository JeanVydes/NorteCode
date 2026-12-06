//! Keeps each session's conversation where the reader left it.
//!
//! The interface draws one transcript and one composer at a time, but a reader
//! who moves between tabs expects to come back to the draft and the scroll
//! position they left. This module remembers, per session, what the transcript
//! held and what the composer was carrying, and swaps that snapshot in and out
//! when the focused session changes.
//!
//! The snapshot is taken when the focused session changes, not on every frame,
//! so streaming a turn costs nothing extra.

use norte_code_wire::SessionKey;

use crate::chip::Draft;

/// What one session's conversation looked like the last time it was on screen.
#[derive(Default)]
pub(crate) struct SessionSnapshot {
    pub(crate) transcript: Option<terminalui::Tree>,
    /// The composer's draft, chips included.
    pub(crate) draft: Option<Draft>,
    /// Where the caret sat in that draft.
    pub(crate) cursor: usize,
}

impl SessionSnapshot {
    pub(crate) fn transcript_tree(&mut self) -> &mut terminalui::Tree {
        self.transcript.get_or_insert_with(|| {
            terminalui::Tree::new(terminalui::node("stream", crate::ui::Transcript::new()))
        })
    }
}

/// The saved conversation of every session that has been on screen.
#[derive(Default)]
pub(crate) struct SessionWorkspace {
    snapshots: std::collections::HashMap<SessionKey, SessionSnapshot>,
    draft: Option<SessionSnapshot>,
}

impl SessionWorkspace {
    /// Save a session's conversation.
    pub(crate) fn put(&mut self, session: &SessionKey, snapshot: SessionSnapshot) {
        self.snapshots.insert(session.clone(), snapshot);
    }

    /// Take a session's saved conversation, leaving the slot empty.
    pub(crate) fn take(&mut self, session: &SessionKey) -> Option<SessionSnapshot> {
        self.snapshots.remove(session)
    }

    /// Save the sessionless draft workspace.
    pub(crate) fn put_draft(&mut self, snapshot: SessionSnapshot) {
        self.draft = Some(snapshot);
    }

    /// Take the saved sessionless draft workspace.
    pub(crate) fn take_draft(&mut self) -> Option<SessionSnapshot> {
        self.draft.take()
    }

    /// Forget a session that was closed or deleted.
    pub(crate) fn forget(&mut self, session: &SessionKey) {
        self.snapshots.remove(session);
    }

    /// Whether nothing is saved.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.snapshots.is_empty()
    }
}

#[cfg(test)]
#[path = "../tests/unit/session_workspace.rs"]
mod tests;
