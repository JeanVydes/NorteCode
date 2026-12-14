//! Private, authenticated controller review. These payloads never enter RAEP history.
use serde::{Deserialize, Serialize};

/// Controller explicitly opts in on its own SSE request. A normal stream does not act as a responder.
pub const REVIEW_REQUEST_HEADER: &str = "x-norte-approval-review";
/// Only the private stream response and subsequent bearer-authenticated control requests carry this value.
pub const CONTROLLER_HEADER: &str = "x-norte-approval-controller";

/// One actual invocation, not a grant to an arbitrary tool or argument pattern.
#[derive(Clone, Serialize, Deserialize)]
pub struct Invocation {
    /// Host-issued pending approval ID.
    pub id: String,
    /// Logical turn and tool call for display.
    pub turn: u64,
    /// Tool call identifier.
    pub call: norte::CallId,
    /// Display name, not an authorization identity.
    pub name: String,
    /// Registered producer/contract identity.
    pub identity: String,
    /// Connected resource generation, when relevant.
    pub resource_generation: Option<String>,
    /// Exact arguments, present only on this private control channel.
    pub arguments: serde_json::Value,
    /// Host configuration revision under which this request was admitted.
    pub config_revision: u64,
}

/// Answer for one exact pending id in the route and session.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    /// Explicit consent or refusal. There is no allow default.
    pub allow: bool,
}
