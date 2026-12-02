//! One open session, as the tab strip needs to draw it.
//!
//! This is the presentation-side view of a mounted session: what it is called,
//! what it is doing, and whether it is waiting for the reader. The state behind
//! it lives in [`crate::session_registry`].

use serde::Serialize;

use crate::ui_model::TurnState;

/// What a session is doing, in the terms the tab strip paints.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TabStatus {
    /// Nothing is running and nothing is waiting.
    #[default]
    Idle,
    /// A turn is running, so the tab shows a spinner.
    Working,
    /// The session needs the reader: a plan to review or a question to answer.
    Waiting,
}

impl TabStatus {
    /// How a session's turn state and pending work map onto the tab glyph.
    ///
    /// Waiting wins over working: a session parked on a question will not
    /// progress until the reader answers, so that is the useful signal.
    pub(crate) fn of(turn: TurnState, awaiting_reader: bool) -> Self {
        if awaiting_reader || turn == TurnState::AwaitingAnswer {
            return Self::Waiting;
        }
        match turn {
            TurnState::Connecting | TurnState::Thinking | TurnState::Streaming => Self::Working,
            TurnState::Idle | TurnState::AwaitingAnswer => Self::Idle,
        }
    }
}

/// One open session's tab.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SessionTab {
    /// The session's key, as the host spells it.
    pub(crate) id: String,
    /// The session's title, when the host reported one.
    pub(crate) title: Option<String>,
    /// What the tab should paint.
    pub(crate) status: TabStatus,
}

impl SessionTab {
    /// A tab for a session with the given status.
    pub(crate) fn new(id: String, title: Option<String>, status: TabStatus) -> Self {
        Self { id, title, status }
    }
}

#[cfg(test)]
#[path = "session_tab_tests.rs"]
mod tests;
