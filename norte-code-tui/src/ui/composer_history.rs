//! Bounded browsing of sent prompts and preservation of the current draft.
const MAX_HISTORY: usize = 200;
/// Sent-message history with the unsent draft stashed while browsing.
#[derive(Default, serde::Serialize)]
pub(super) struct History {
    /// Oldest first.
    entries: Vec<String>,
    /// Position into `entries` from the back while browsing; `0` is the
    /// newest. `None` when the user is not browsing.
    browse: Option<usize>,
    /// The text in the composer when browsing began.
    draft: String,
}

impl History {
    /// Retain a sent message; browsing resets.
    pub(super) fn push(&mut self, text: &str) {
        if text.is_empty() || self.entries.last().is_some_and(|last| last == text) {
            return;
        }
        self.entries.push(text.to_owned());
        if self.entries.len() > MAX_HISTORY {
            self.entries.remove(0);
        }
        self.browse = None;
        self.draft.clear();
    }

    /// Recall the next-older message; `draft` is the text being edited.
    pub(super) fn older(&mut self, draft: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let offset = match self.browse {
            None => {
                self.draft = draft.to_string();
                0
            }
            Some(offset) => {
                if offset.saturating_add(1) >= self.entries.len() {
                    return None;
                }
                offset.saturating_add(1)
            }
        };
        self.browse = Some(offset);
        self.entries.iter().rev().nth(offset).cloned()
    }

    /// Recall the next-newer message, or the stashed draft at the bottom.
    pub(super) fn newer(&mut self) -> Option<String> {
        let offset = self.browse?;
        if offset == 0 {
            self.browse = None;
            return Some(std::mem::take(&mut self.draft));
        }
        self.browse = Some(offset.saturating_sub(1));
        self.entries
            .get(self.entries.len().checked_sub(offset)?)
            .cloned()
    }
}
