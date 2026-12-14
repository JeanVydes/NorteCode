//! Explicit opt-in item pagination. Standard turn pages retain their existing semantics.
use crate::HistoryItemPayload;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Private-to-the-requester frame type, never a standard, turn-based `HISTORY_PAGE`.
pub const HISTORY_WINDOW_FRAME: &str = "norte_code.history_window_v2";
/// Largest number of items accepted in a history request.
pub const HISTORY_PAGE_MAX_ITEMS: u64 = 100;
/// Maximum serialized JSON payload size, excluding the transport envelope.
pub const HISTORY_WINDOW_BYTES: usize = 256 * 1024;

/// The caller must opt in even on the first request, and verify the version in every reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryWindowVersion {
    /// Bounded active graph items, oldest first within each backwards page.
    #[serde(rename = "items_v2")]
    ItemsV2,
}

/// Server-defined continuation. Clients echo it verbatim; it conveys no authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HistoryWindowCursor(String);
impl HistoryWindowCursor {
    /// A malformed or oversized cursor is stale, never an instruction to restart silently.
    pub const MAX_BYTES: usize = 2048;
    /// Encodes the host's bounded snapshot and position.
    pub fn encode<T: Serialize>(position: &T) -> Option<Self> {
        let bytes = serde_json::to_vec(position).ok()?;
        let token = URL_SAFE_NO_PAD.encode(bytes);
        (token.len() <= Self::MAX_BYTES).then_some(Self(token))
    }
    /// Decodes a continuation for the host; the caller must still validate its scope.
    #[must_use]
    pub fn decode<T: DeserializeOwned>(&self) -> Option<T> {
        if self.0.len() > Self::MAX_BYTES {
            return None;
        }
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(&self.0).ok()?).ok()
    }
}

/// Request one bounded active-history page or explicitly request archives (not yet supported).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryWindowRequest {
    /// Required negotiation on each request.
    pub pagination: HistoryWindowVersion,
    /// Echo the host cursor for the older page; omit to start at the newest item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<HistoryWindowCursor>,
    /// Hard item limit on this page (1–100).
    pub limit: u64,
    /// Archived rewind entries presently require legacy turn-based retrieval.
    #[serde(default)]
    pub include_rewound: bool,
}

/// One response to an opted-in caller.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryWindowReply {
    /// Echo of the negotiated version.
    pub pagination: HistoryWindowVersion,
    /// Distinguishes a truly empty page from stale, oversized or unsupported requests.
    #[serde(flatten)]
    pub outcome: HistoryWindowOutcome,
}

/// Active-history items or a recoverable typed outcome.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HistoryWindowOutcome {
    /// Items in chronological graph order; prepend each older page.
    Page {
        /// Complete visible items only.
        items: Vec<HistoryItemPayload>,
        /// Cursor to the next older item; absent only at end of history.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<HistoryWindowCursor>,
    },
    /// Rewind/compaction or an invalid, mismatched or foreign cursor: start a new walk.
    StaleCursor,
    /// Retained rewind archive rows do not have durable nodes: request legacy history.
    ArchivedHistoryUnsupported,
    /// All verifiable recent items have been delivered; an older compaction
    /// had no attested boundary. This is not a complete or empty transcript.
    EarlierHistoryUnavailable,
    /// One full item cannot be returned: retrieve through legacy history/export.
    ItemTooLarge,
}
