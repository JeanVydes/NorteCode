//! Portable history, replay, and rewind response payloads.

use super::*;

#[path = "history_window.rs"]
mod window;
pub use window::*;

/// What a replayed message carries, so the client renders it the way the
/// conversation originally drew it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayedKind {
    /// Plain text the model or the human said.
    Text,
    /// Reasoning the model produced.
    Reasoning,
    /// A tool call the model asked for.
    ToolCall,
    /// The result of a tool call.
    ToolResult,
    /// A refusal the model produced.
    Refusal,
}

impl ReplayedKind {
    /// The transcript representation for this part and its speaker.
    #[must_use]
    pub fn history_item(self, role: MessageRole) -> HistoryItemKind {
        match self {
            Self::Text => role.history_item(),
            Self::Reasoning => HistoryItemKind::Reasoning,
            Self::ToolCall => HistoryItemKind::ToolCall,
            Self::ToolResult => HistoryItemKind::ToolResult,
            Self::Refusal => HistoryItemKind::Refusal,
        }
    }
}

/// One item of a history page.
///
/// The wire's plain form of one history entry: who spoke, what they said, and
/// when. A host that keeps more — a rewound flag, an origin, a tool call —
/// maps it onto these fields; the data the wire has no field for stays in
/// `provenance`.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryItem {
    /// The item's stable id.
    pub id: String,
    /// The kind of history item.
    pub kind: HistoryItemKind,
    /// The item's text.
    pub content: String,
    /// When it was created, as Unix milliseconds.
    pub created_at: i64,
    /// The turn it belongs to, when it belongs to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// Who spoke.
    pub role: MessageRole,
    /// What the host knows about where the item came from, when it knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<serde_json::Value>,
    /// The tool call this item belongs to, for a call or its result.
    ///
    /// It is what lets a client match a result to its call: the order alone
    /// shifts every later result when one call has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
}

/// One ordered, authorized page of a session's committed history.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryPage {
    /// An older compaction cannot be verified. Not an execution or transport error.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub earlier_history_unavailable: bool,
    /// The page's items, oldest first.
    pub items: Vec<HistoryItem>,
    /// Whether an earlier page remains.
    pub has_more: bool,
    /// Exclusive turn cursor for the preceding page, when provided by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// Exact product operation name for reading a page through RAEP 2 Invoke.
pub const HISTORY_PAGE_OPERATION: &str = "norte.history.page";
/// Opaque version string for the history page operation.
pub const HISTORY_PAGE_VERSION: &str = "1";

/// A bounded history request for the session authorized by its resource.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryPageRequest {
    /// Exclusive opaque turn cursor returned by a previous page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_turn_id: Option<String>,
    /// Target item count. The host preserves a turn's integrity.
    #[schemars(range(min = 1, max = 100))]
    pub limit: u16,
}

/// One page of a session's history, as the host sends it.
///
/// It is the payload of `HISTORY_PAGE` and the body of a plain history request,
/// so the host that writes it and the client that reads it use this one shape.
/// `content` is either the text or an object naming its role, which is what an
/// older host wrote.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HistoryPagePayload {
    /// True only at the end of the verified suffix of a pre-anchor transcript.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub earlier_history_unavailable: bool,
    /// The page's items, oldest first.
    #[serde(default)]
    pub items: Vec<HistoryItemPayload>,
    /// Whether an earlier page remains.
    #[serde(default)]
    pub has_more: bool,
    /// Exclusive turn cursor for the preceding page, when supplied by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

impl HistoryPagePayload {
    /// Decode a page identically for request replies and server events.
    #[must_use]
    pub fn into_page(self) -> crate::HistoryPage {
        crate::HistoryPage {
            earlier_history_unavailable: self.earlier_history_unavailable,
            has_more: self.has_more || self.next.is_some(),
            next: self.next,
            items: self
                .items
                .into_iter()
                .enumerate()
                .map(|(index, item)| item.into_wire(index))
                .collect(),
        }
    }
}

/// One item of a [`HistoryPagePayload`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HistoryItemPayload {
    /// The item's stable id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The turn it belongs to, in the wire's spelling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// Who spoke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<MessageRole>,
    /// What kind of content it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<HistoryItemKind>,
    /// The content, as text or as the older object form.
    #[serde(default)]
    pub content: HistoryContentPayload,
    /// When it was created, as Unix milliseconds.
    #[serde(default)]
    pub timestamp: i64,
    /// What the host knows about where it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<serde_json::Value>,
    /// Whether the item was removed from the active context by a rewind.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewound: bool,
    /// Whether the host cut the content short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// The tool call this item belongs to, for a call or its result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
}

/// The content of one history item, in either shape a host has written.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HistoryContentPayload {
    /// The text alone.
    Text(String),
    /// The text with the role beside it.
    Structured(HistoryContentDetails),
}

impl Default for HistoryContentPayload {
    fn default() -> Self {
        Self::Text(String::new())
    }
}

/// A history item's content with its role.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryContentDetails {
    /// Who spoke.
    pub role: MessageRole,
    /// The text.
    pub content: String,
}

impl HistoryItemPayload {
    /// The item as the protocol's plain history entry.
    #[must_use]
    pub fn into_wire(self, index: usize) -> HistoryItem {
        let (speaker, content) = match self.content {
            HistoryContentPayload::Text(content) => (self.role, content),
            HistoryContentPayload::Structured(content) => (Some(content.role), content.content),
        };
        let role = speaker.unwrap_or(MessageRole::Unknown);
        let kind = self.kind.unwrap_or_else(|| role.history_item());
        HistoryItem {
            id: self.id.unwrap_or_else(|| {
                self.turn_id.as_ref().map_or_else(
                    || format!("history:{index}"),
                    |turn| format!("{turn}:{index}"),
                )
            }),
            kind,
            content,
            created_at: self.timestamp,
            turn_id: self.turn_id,
            role,
            provenance: self.origin,
            call_id: self.call_id,
        }
    }
}

/// History was rewound to a turn, as the host reports it.
///
/// The rewrite removed turns from the active context, and `side_effects`
/// names the tool calls that ran in them: the reader is told what happened
/// outside the conversation so they can undo it themselves.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HistoryRewoundPayload {
    /// The turn rewound to, in the wire's spelling.
    #[serde(default)]
    pub to_turn_id: Option<String>,
    /// Whether the turn itself was removed too.
    #[serde(default)]
    pub inclusive: bool,
    /// The turns that were removed.
    #[serde(default)]
    pub rewound_turn_ids: Vec<String>,
    /// The tool calls that ran in those turns.
    #[serde(default)]
    pub side_effects: Vec<HistorySideEffectPayload>,
    /// Whether the workspace was restored from a snapshot.
    #[serde(default)]
    pub workspace_restored: bool,
}

/// One tool call that ran in a rewound turn.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistorySideEffectPayload {
    /// The call's id.
    pub tool_call_id: String,
    /// The tool the model called.
    pub tool_name: String,
    /// What it may have changed, as RAEP classifies it.
    pub side_effects: crate::ToolSideEffects,
}

/// The role a portable text history may carry.
///
/// The text bundle formats (export, import, the RAEP history page) restore only
/// what a person or the model said; tool and system content is either
/// reproducible or the host's own.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextRole {
    /// A user message.
    User,
    /// An assistant message.
    Assistant,
}

/// The kind of one history item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryItemKind {
    /// User-authored text.
    User,
    /// Assistant-authored text.
    Assistant,
    /// Tool output.
    Tool,
    /// A system event.
    SystemEvent,
    /// Assistant reasoning.
    Reasoning,
    /// A tool invocation.
    ToolCall,
    /// A tool result.
    ToolResult,
    /// A refusal.
    Refusal,
}
