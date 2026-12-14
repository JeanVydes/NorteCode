//! Structured request arguments and command options.

use super::*;

/// A client request: a numbered command for the service.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientRequest {
    /// Chosen by the client and echoed on every event that answers it.
    pub request_id: u64,
    /// What to do.
    pub kind: ClientRequestKind,
}

/// One tool and the rule currently deciding whether it may run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolInfo {
    /// The tool name.
    pub name: String,
    /// Whether a call is allowed.
    pub allowed: bool,
    /// Which rule decides it.
    pub scope: RuleScope,
}

/// Which attachments a session fork copies from the source session.
///
/// Every flag defaults to `false`: an old fork that asked for no copies keeps
/// copying none. Whether uploads and outputs are copied by default, and what
/// the host does with the flags, is decided by the host, not by the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkInclude {
    /// Whether the fork copies the source session's uploads.
    #[serde(default)]
    pub uploads: bool,
    /// Whether the fork copies the source session's produced outputs.
    #[serde(default)]
    pub outputs: bool,
    /// Whether the fork copies the source session's workspace.
    #[serde(default)]
    pub workspace: bool,
}

/// The strategy a `SESSION_COMPACT` uses when it names none.
pub(super) const fn default_compact_strategy() -> CompactStrategy {
    CompactStrategy::Summarize
}

/// How a compaction replaces the history it removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactStrategy {
    /// Summarise the removed history and seed a fresh session with it.
    Summarize,
    /// Drop the removed history without summarising it.
    Truncate,
}

/// Why a compaction was requested.
///
/// Clients ask for manual compaction with [`CompactTrigger::Manual`].
/// `Auto` is reserved for the server itself: it names a compaction the
/// service started without a client request (for example the automatic
/// context-threshold compaction).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactTrigger {
    /// A client asked for compaction explicitly.
    #[default]
    Manual,
    /// The server started compaction on its own (automatic).
    Auto,
}

/// What happens to the workspace when history is rewound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RewindWorkspace {
    /// Leave the workspace files as they are.
    Keep,
    /// Restore the workspace to the snapshot at the rewind point.
    Restore,
}

/// The shape a service event's turn answer must take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseFormatType {
    /// Plain text.
    Text,
    /// JSON validated against [`ResponseFormat::schema`].
    JsonSchema,
}

/// The shape a `SendMessage` turn's final answer must take.
///
/// The wire key is `type`, as the standard names it: `{"type":"text"}` or
/// `{"type":"json_schema","schema":...,"strict":...}`. The Rust field is
/// called `kind` because `type` is a keyword.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseFormat {
    /// Which shape the answer takes.
    #[serde(rename = "type")]
    pub kind: ResponseFormatType,
    /// The JSON Schema the `json_schema` answer must validate against.
    ///
    /// At most 16 KiB with local `$ref` only, as the standard requires; the
    /// host validates that, not the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<serde_json::Value>,
    /// Whether a schema-invalid answer fails the turn, instead of earning a
    /// correction message to the provider.
    #[serde(default)]
    pub strict: bool,
}

/// A model chosen for a session and not yet applied.
///
/// A provider/model pair is never one string: a model id may carry slashes
/// of its own, so the two are never written as one to be taken apart again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingModel {
    /// The provider that serves it.
    pub provider: String,
    /// The model id.
    pub model: String,
}

/// A model, reasoning or budget change waiting for the next turn.
///
/// This is what a session configure with `apply: next_turn` carries: the
/// service stores it when the turn is busy and applies it when the next turn
/// starts. Every field is optional and means "change only this".
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingOverride {
    /// The model switch waiting for the next turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<PendingModel>,
    /// The reasoning setting waiting for the next turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Reasoning>,
}

/// When a session configure is applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigureApply {
    /// Apply immediately; refused when a turn is running.
    #[default]
    Now,
    /// Queue for the next turn boundary.
    NextTurn,
}

/// Which sections an export bundle carries.
///
/// One `Include` per section, not a bool: a client that was upgraded may send
/// a section this build does not know, and `Unset` is different from `No` in a
/// patch. The flags are independent, so this is a set and not one state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportInclude {
    /// Whether child session histories are included.
    #[serde(default)]
    pub children: Include,
    /// Whether uploaded blobs are included.
    #[serde(default)]
    pub uploads: Include,
    /// Whether detached job outputs are included.
    #[serde(default)]
    pub job_output: Include,
    /// Whether produced outputs are included.
    #[serde(default)]
    pub outputs: Include,
    /// Whether the workspace manifest is included.
    #[serde(default)]
    pub workspace: Include,
}

/// Whether one section of an export bundle is wanted.
///
/// It reads from a boolean, which is what a client sends today, and writes as
/// its name, so `unset`, `yes` and `no` stay distinguishable in a response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Include {
    /// The client did not say; the host default applies.
    #[default]
    Unset,
    /// Include the section.
    Yes,
    /// Leave the section out.
    No,
}

impl<'de> serde::Deserialize<'de> for Include {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Written {
            Flag(bool),
            Name(String),
        }

        Ok(match Written::deserialize(deserializer)? {
            Written::Flag(true) => Self::Yes,
            Written::Flag(false) => Self::No,
            Written::Name(name) => match name.as_str() {
                "unset" => Self::Unset,
                "yes" => Self::Yes,
                "no" => Self::No,
                other => {
                    return Err(serde::de::Error::unknown_variant(
                        other,
                        &["unset", "yes", "no"],
                    ));
                }
            },
        })
    }
}

impl Include {
    /// Whether the section is wanted.
    #[must_use]
    pub fn is_wanted(self) -> bool {
        matches!(self, Self::Yes)
    }
}

impl ExportInclude {
    /// Whether any section beyond the session itself is asked for.
    ///
    /// The sections are independent flags, not one state: a client may want
    /// uploads without job output. A host that supports none of them asks this
    /// instead of listing them.
    #[must_use]
    pub fn asks_for_more(self) -> bool {
        self.children.is_wanted()
            || self.uploads.is_wanted()
            || self.job_output.is_wanted()
            || self.outputs.is_wanted()
            || self.workspace.is_wanted()
    }
}

impl Default for ExportInclude {
    /// The host default: children, uploads, job output and outputs on.
    fn default() -> Self {
        Self {
            children: Include::Yes,
            uploads: Include::Yes,
            job_output: Include::Yes,
            outputs: Include::Yes,
            workspace: Include::No,
        }
    }
}

/// What to do when an export is requested while a session is busy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportQuiesce {
    /// Refuse with `SESSION_BUSY` when the session is not idle.
    #[default]
    Reject,
    /// Wait for the session to become idle before exporting.
    Wait {
        /// How long to wait, in seconds (0 means the default).
        #[serde(default)]
        timeout_s: u64,
    },
    /// Stop the session's background jobs first, then export.
    KillJobs,
}

/// The declared side effects of one tool call that a rewind removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideEffect {
    /// The tool call id.
    pub tool_call_id: String,
    /// The tool name the model called.
    pub tool_name: String,
    /// The declared side effects, in the wire's spelling.
    pub side_effects: String,
}
