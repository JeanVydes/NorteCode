/// A canonical `child_session_started` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalChildSessionStarted {
    /// The `child_session_id` value.
    pub child_session_id: String,
    #[serde(default)]
    /// The `agent_id` value.
    pub agent_id: String,
    #[serde(default)]
    /// The `tool_call_id` value.
    pub tool_call_id: String,
    #[serde(default)]
    /// The `lifetime` value.
    pub lifetime: crate::ChildLifetime,
    #[serde(default)]
    /// The `task_summary` value.
    pub task_summary: String,
}

/// A canonical `child_session_updated` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalChildSessionUpdated {
    /// The `child_session_id` value.
    pub child_session_id: String,
    /// The `state` value.
    pub state: crate::ChildState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `phase` value.
    pub phase: Option<crate::Phase>,
    #[serde(default)]
    /// The `reason` value.
    pub reason: crate::ChildStateReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `result` value.
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `output_schema_valid` value.
    pub output_schema_valid: Option<bool>,
}

/// A canonical `delegator_state_changed` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalDelegatorStateChanged {
    /// The `child_session_id` value.
    pub child_session_id: String,
    #[serde(default)]
    /// The `delegator_suspended` value.
    pub delegator_suspended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `by` value.
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `queued_messages` value.
    pub queued_messages: Option<usize>,
}

/// A canonical `error` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalError {
    /// The `code` value.
    pub code: crate::ErrorCode,
    #[serde(default)]
    /// The `message` value.
    pub message: String,
}
