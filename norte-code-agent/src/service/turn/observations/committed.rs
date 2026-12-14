//! Exact, post-commit observations. Raw stream fragments may be retried,
//! superseded, or never committed; they cannot open a visible message.

use super::{
    MAX_FACTS, MAX_TEXT_BYTES, NodeId, ObservedTurn, Prefix, TurnCursor, TurnFact, TurnReadError,
    Uuid, Window,
};
use crate::runtime::Node;
use norte::{Part, Role};

impl Window {
    pub(in crate::service) fn committed(&self, id: NodeId, node: Option<&Node>) {
        let Some(node) = node.filter(|node| node.id == id && node.message.role == Role::Assistant)
        else {
            return self.interrupt();
        };
        self.state.send_if_modified(|prefix| {
            if prefix.ended() {
                return false;
            }
            match prefix.message(id, &node.message.parts, self.tool_status) {
                Ok(changed) => changed,
                Err(error) => {
                    prefix.failure = Some(error);
                    true
                }
            }
        });
    }
}

impl Prefix {
    // Check the entire visible batch before copying any payload or opening a
    // message. Reserve both boundaries and the eventual terminal fact.
    fn message(
        &mut self,
        id: NodeId,
        parts: &[Part],
        tool_status: bool,
    ) -> Result<bool, TurnReadError> {
        let mut bytes = self.bytes;
        let mut visible = Vec::new();
        let capacity = MAX_FACTS.saturating_sub(self.facts.len().saturating_add(3));
        for part in parts {
            match part {
                Part::Reasoning(_) => (),
                // The committed request is not evidence that the tool ran.
                // Only the runner's lifecycle events produce tool facts.
                Part::ToolCall(_) if tool_status => (),
                Part::Text(text) if text.citations.is_empty() => {
                    let index = u32::try_from(visible.len()).map_err(|_| TurnReadError::Gap)?;
                    bytes = bytes
                        .checked_add(text.text.len())
                        .ok_or(TurnReadError::Gap)?;
                    if bytes > MAX_TEXT_BYTES || visible.len() >= capacity {
                        return Err(TurnReadError::Gap);
                    }
                    visible.push((index, text.text.as_str()));
                }
                _ => return Err(TurnReadError::Indeterminate),
            }
        }
        // Cancellation may commit an interrupted assistant with no visible parts.
        if visible.is_empty() {
            return Ok(false);
        }
        self.bytes = bytes;
        self.facts.push(TurnFact::Opened(id));
        self.facts
            .extend(visible.into_iter().map(|(index, text)| TurnFact::Text {
                message: id,
                index,
                text: text.into(),
            }));
        self.facts.push(TurnFact::Closed(id));
        Ok(true)
    }
}

impl TurnCursor {
    /// Canonical volatile checkpoint, not a session capability or acknowledgment.
    #[must_use]
    pub fn checkpoint(self) -> String {
        format!("{}.{}", self.window.simple(), self.offset)
    }
}

impl ObservedTurn {
    /// Opaque correlation only. Possessing this value grants no access.
    #[must_use]
    pub fn id(&self) -> Uuid {
        self.0.id
    }

    /// Restore a position in this reader's published prefix.
    ///
    /// # Errors
    /// Rejects noncanonical, foreign, zero and not-yet-published positions.
    pub fn parse_checkpoint(&self, value: &str) -> Result<TurnCursor, TurnReadError> {
        let invalid = TurnReadError::InvalidCursor;
        let (_, position) = value.split_once('.').ok_or(invalid)?;
        let offset = position.parse::<usize>().map_err(|_| invalid)?;
        let cursor = TurnCursor {
            window: self.id(),
            offset,
        };
        if offset == 0 || cursor.checkpoint() != value || offset > self.0.state.borrow().facts.len()
        {
            return Err(invalid);
        }
        Ok(cursor)
    }
}
