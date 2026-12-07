use serde::{Deserialize, Serialize};

/// A canonical `plugin_message_injected` payload.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CanonicalPluginMessageInjected {
    /// The plugin that supplied the message.
    pub plugin_id: String,
    /// The tool call that carried the effect.
    pub call_id: String,
    /// The number of parts in the injected message.
    pub parts: usize,
}

/// A canonical `plugin_message_rejected` payload.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CanonicalPluginMessageRejected {
    /// The plugin that supplied the message.
    pub plugin_id: String,
    /// The tool call that carried the effect.
    pub call_id: String,
    /// Why the host refused the message.
    pub reason: String,
}

/// A canonical `job_started` payload.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CanonicalJobStarted {
    /// The job id.
    pub job_id: String,
    /// The source tool call id.
    pub tool_call_id: String,
    /// The command or task label.
    pub command: String,
    /// When the job started, in milliseconds since the epoch.
    pub started_at: u64,
    /// The effective limits, when present.
    #[serde(default)]
    pub limits: Option<crate::JobLimits>,
}

/// A canonical `job_finished` payload.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CanonicalJobFinished {
    /// The job id.
    pub job_id: String,
    /// The final job record.
    pub job: crate::JobInfo,
    /// Whether the result started a new turn.
    pub triggered_new_turn: bool,
    /// The turn started for this result, when one was started.
    #[serde(default)]
    pub new_turn_id: Option<String>,
    /// The active turn that received this result, when one was injected.
    #[serde(default)]
    pub injected_into_turn_id: Option<String>,
}

/// A canonical `history_rewound` payload.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CanonicalHistoryRewound {
    /// The turn rewound to.
    pub to_turn_id: String,
    /// Whether that turn itself was removed.
    pub inclusive: bool,
    /// The turns removed by the rewind.
    pub rewound_turn_ids: Vec<String>,
    /// The tool calls with side effects in the removed turns.
    pub side_effects: Vec<crate::SideEffect>,
    /// Whether the workspace was restored to the rewind point.
    pub workspace_restored: bool,
}
