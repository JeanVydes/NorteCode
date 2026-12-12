//! The state of every session the interface knows about.
//!
//! One `UiModel` holds the interface's shared state and points at whichever
//! session is focused. This registry holds the per-session state for all of
//! them, so a session that is not focused keeps its turn, its question and its
//! lists intact while another one works.

use std::collections::HashMap;

use norte_code_wire::SessionKey;

use crate::session_state::SessionScopedState;

/// Per-session state, keyed by the session it belongs to.
#[derive(Default)]
pub(crate) struct SessionRegistry {
    entries: HashMap<SessionKey, SessionScopedState>,
    /// The session the interface is looking at.
    focused: Option<SessionKey>,
    /// The slot used while no session is focused, so a draft has somewhere to
    /// keep its state without inventing a session key.
    detached: SessionScopedState,
}

impl SessionRegistry {
    /// The session the interface is looking at.
    pub(crate) fn focused(&self) -> Option<&SessionKey> {
        self.focused.as_ref()
    }

    /// Focus a session, creating its slot if this is the first time it is seen.
    pub(crate) fn focus(&mut self, session: &SessionKey) {
        self.entries.entry(session.clone()).or_default();
        self.focused = Some(session.clone());
    }
    pub(crate) fn replace_focus(&mut self, session: Option<SessionKey>) -> Option<SessionKey> {
        std::mem::replace(&mut self.focused, session)
    }

    /// Point the interface at no session, keeping every session's state.
    pub(crate) fn unfocus(&mut self) {
        self.focused = None;
    }

    /// The state of the focused session, or the detached slot when nothing is
    /// focused, so a draft still has somewhere to keep its state.
    pub(crate) fn focused_state(&self) -> &SessionScopedState {
        match self.focused.as_ref() {
            Some(key) => self.entries.get(key).unwrap_or(&self.detached),
            None => &self.detached,
        }
    }
    /// The state of a particular session.
    pub(crate) fn state(&self, session: &SessionKey) -> Option<&SessionScopedState> {
        self.entries.get(session)
    }

    /// The state of a particular session, creating it if it is new.
    pub(crate) fn state_mut(&mut self, session: &SessionKey) -> &mut SessionScopedState {
        self.entries.entry(session.clone()).or_default()
    }

    /// A restarted transport has a fresh client ID. Preserve conversations and
    /// drafts, but never reuse a previous process's authority in any tab.
    pub(crate) fn transport_lost(&mut self) -> bool {
        use crate::ui_model::SessionAttachmentState;
        let mut changed = false;
        for state in self
            .entries
            .values_mut()
            .chain(std::iter::once(&mut self.detached))
        {
            changed |= state.client_id.take().is_some();
            changed |= state.control_mode.take().is_some();
            changed |= std::mem::take(&mut state.takeover_pending);
            if matches!(
                state.attachment,
                SessionAttachmentState::Ready
                    | SessionAttachmentState::Attached
                    | SessionAttachmentState::Connecting
            ) {
                state.attachment = SessionAttachmentState::Failed {
                    reason: "connection closed; Ctrl+R reconnects".into(),
                };
                changed = true;
            }
        }
        changed
    }

    /// Every session currently held, in no particular order.
    #[cfg(test)]
    pub(crate) fn keys(&self) -> Vec<&SessionKey> {
        self.entries.keys().collect()
    }

    /// Whether a state slot exists for this session.
    #[cfg(test)]
    pub(crate) fn holds(&self, session: &SessionKey) -> bool {
        self.entries.contains_key(session)
    }

    /// Forget a session that was deleted or cleared.
    pub(crate) fn forget(&mut self, session: &SessionKey) {
        self.entries.remove(session);
        if self.focused.as_ref() == Some(session) {
            self.focused = None;
        }
    }
    /// The focused session's state, creating a slot when focus exists but the
    /// entry does not, or returning a detached slot when nothing is focused.
    pub(crate) fn focused_state_mut_or_insert(&mut self) -> &mut SessionScopedState {
        match self.focused.clone() {
            Some(key) => self.entries.entry(key).or_default(),
            None => &mut self.detached,
        }
    }

    /// Forget everything; used when the host clears its data.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Every held session, in a stable order so tabs do not shuffle.
    pub(crate) fn ordered(&self) -> Vec<&SessionKey> {
        let mut keys = self.entries.keys().collect::<Vec<_>>();
        keys.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        keys
    }

    /// How many sessions are held.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
#[path = "../tests/unit/session_registry.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/session_registry_multitab.rs"]
mod multitab_tests;
