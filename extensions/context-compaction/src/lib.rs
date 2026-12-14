//! Request-only reduction of old tool observations. Only visible result text is
//! eligible, never tool envelopes, durable messages or private inference context.
#![forbid(unsafe_code)]

mod activate;
mod preview;
mod speculative;
pub use preview::{ContextCompaction, Preview, manifest};

/// Stable contribution owner used by the policy and its loadable trusted adapter.
pub const EXTENSION_ID: &str = "context-compaction";

use norte_code_plugin_api::{
    HistoryContentPayload, HistoryItemKind, HistoryItemPayload, MessageRole,
};
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
};

/// Two replaceable policies for the same visible tool observation.
#[derive(Clone, Copy, Debug)]
pub enum ObservationPolicy {
    /// Replace old output with a marker independent of its contents.
    Mask,
    /// Keep at most this many original UTF-8 bytes before the marker.
    Excerpt(NonZeroUsize),
}

const MARKER: &str = "[earlier tool output omitted]";

impl ObservationPolicy {
    fn replacement(self, text: &str) -> Option<String> {
        match self {
            Self::Mask => (text.len() > MARKER.len()).then(|| MARKER.into()),
            Self::Excerpt(bytes) => {
                let end = text.floor_char_boundary(bytes.get().min(text.len()));
                (end.saturating_add("… ".len()).saturating_add(MARKER.len()) < text.len())
                    .then(|| format!("{}… {MARKER}", &text[..end]))
            }
        }
    }
}

/// Proposed edit for exactly one visible result part, not its surrounding envelope.
#[derive(Debug, PartialEq, Eq)]
pub struct TextEdit<'a> {
    /// Exact public item identity, not independent authority to address a graph.
    pub part: &'a str,
    /// The still-present call, used for correlation.
    pub call: &'a str,
    /// Replacement for the *request*, never written over the original.
    pub text: String,
}

/// Candidate over visible bytes only, not a token count or model-window estimate.
#[derive(Debug)]
pub struct Candidate<'a> {
    /// Total visible UTF-8 bytes before reduction.
    pub before: usize,
    /// Total visible UTF-8 bytes after applying the entire proposal.
    pub after: usize,
    /// Oldest eligible observations first.
    pub edits: Vec<TextEdit<'a>>,
}

/// The supplied snapshot cannot safely satisfy the requested budget.
#[derive(Debug, PartialEq, Eq)]
pub enum CannotPrepare {
    /// A part lacks a stable, unique identity.
    AmbiguousIdentity,
    /// Even all allowed reductions leave too many bytes.
    ProtectedBytes {
        /// Smallest visible projection this policy can produce.
        minimum: usize,
    },
    /// Total visible bytes cannot be represented.
    SizeOverflow,
}

fn text(row: &HistoryItemPayload) -> &str {
    match &row.content {
        HistoryContentPayload::Text(s) => s,
        HistoryContentPayload::Structured(s) => &s.content,
    }
}

/// Prepare request-only edits over a bound, authorized snapshot in chronological order.
/// Unnumbered parts, the latest complete turns, ambiguous calls and every non-result
/// part are retained. No graph, provider, namespace or grant is inferred from an ID.
///
/// # Errors
/// Refuses ambiguous inputs or an unachievable budget; no partial edits are activated.
pub fn prepare(
    rows: &[HistoryItemPayload],
    policy: ObservationPolicy,
    visible_byte_budget: usize,
    retain_recent_turns: NonZeroUsize,
) -> Result<Candidate<'_>, CannotPrepare> {
    prepare_allowed(
        rows,
        policy,
        visible_byte_budget,
        retain_recent_turns,
        |_| true,
    )
}

/// Select only slots proven editable in the specific request snapshot. Unbound
/// text still consumes the visible budget, even when it resembles an editable result.
///
/// # Errors
/// Returns the same errors as [`prepare`], without claiming savings for protected slots.
pub fn prepare_allowed(
    rows: &[HistoryItemPayload],
    policy: ObservationPolicy,
    visible_byte_budget: usize,
    retain_recent_turns: NonZeroUsize,
    allowed: impl Fn(&str) -> bool,
) -> Result<Candidate<'_>, CannotPrepare> {
    plan(
        rows,
        policy,
        Some(visible_byte_budget),
        retain_recent_turns,
        allowed,
    )
}

// Empty identifiers cannot establish correlation or count as a retained turn.
fn identity(value: Option<&str>) -> Option<&str> {
    value.filter(|id| !id.is_empty())
}

fn recent_turns(rows: &[HistoryItemPayload], retain_recent_turns: NonZeroUsize) -> HashSet<&str> {
    let mut recent = HashSet::new();
    for turn in rows
        .iter()
        .rev()
        .filter_map(|row| identity(row.turn_id.as_deref()))
    {
        recent.insert(turn);
        if recent.len() == retain_recent_turns.get() {
            break;
        }
    }
    recent
}

fn plan(
    rows: &[HistoryItemPayload],
    policy: ObservationPolicy,
    budget: Option<usize>,
    retain_recent_turns: NonZeroUsize,
    allowed: impl Fn(&str) -> bool,
) -> Result<Candidate<'_>, CannotPrepare> {
    let mut identities = HashSet::new();
    let mut calls = HashMap::new();
    let mut before = 0usize;
    for (i, row) in rows.iter().enumerate() {
        if !row
            .id
            .as_deref()
            .is_some_and(|id| !id.is_empty() && identities.insert(id))
        {
            return Err(CannotPrepare::AmbiguousIdentity);
        }
        before = before
            .checked_add(text(row).len())
            .ok_or(CannotPrepare::SizeOverflow)?;
        if let (
            Some(turn),
            Some(call),
            Some(HistoryItemKind::ToolCall),
            Some(MessageRole::Assistant),
        ) = (
            identity(row.turn_id.as_deref()),
            identity(row.call_id.as_deref()),
            row.kind,
            row.role,
        ) {
            calls
                .entry((turn, call))
                .and_modify(|unique| *unique = None)
                .or_insert(Some(i));
        }
    }
    let recent = recent_turns(rows, retain_recent_turns);
    let mut candidate = Candidate {
        before,
        after: before,
        edits: Vec::new(),
    };
    for (i, row) in rows.iter().enumerate() {
        // Automatic pruning is best-effort: select one representable oldest-first batch.
        // An explicit byte budget, in contrast, must never report partial success.
        if budget.is_none()
            && candidate.edits.len()
                == norte_code_plugin_api::context_projection::ProjectionEdits::MAX_EDITS
            || budget.is_some_and(|budget| candidate.after <= budget)
        {
            break;
        }
        let (
            Some(turn),
            Some(call),
            Some(part),
            Some(HistoryItemKind::ToolResult),
            Some(MessageRole::Tool),
        ) = (
            identity(row.turn_id.as_deref()),
            identity(row.call_id.as_deref()),
            row.id.as_deref(),
            row.kind,
            row.role,
        )
        else {
            continue;
        };
        if let HistoryContentPayload::Structured(body) = &row.content
            && body.role != MessageRole::Tool
        {
            continue;
        }
        if !allowed(part)
            || recent.contains(turn)
            || !calls
                .get(&(turn, call))
                .is_some_and(|at| at.is_some_and(|j| j < i))
        {
            continue;
        }
        let original = text(row);
        if let Some(replacement) = policy.replacement(original) {
            candidate.after = candidate
                .after
                .saturating_sub(original.len().saturating_sub(replacement.len()));
            candidate.edits.push(TextEdit {
                part,
                call,
                text: replacement,
            });
        }
    }
    if budget.is_some_and(|budget| candidate.after > budget) {
        Err(CannotPrepare::ProtectedBytes {
            minimum: candidate.after,
        })
    } else {
        Ok(candidate)
    }
}
