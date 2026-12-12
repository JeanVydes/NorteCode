//! A host authorizes a specific call, then admits it at executor dispatch.
use norte::domain::part::ToolCallPart;
use norte::id::{SessionId, ToolName};

/// A move-only admission check. Consuming it does not guarantee an external
/// effect happens exactly once: the executor and its journal own that boundary.
pub(crate) type Claim = Box<dyn FnOnce(SessionId, u64, &ToolCallPart) -> Result<(), String> + Send>;

#[async_trait::async_trait]
pub(crate) trait ExecutionPolicy: Send + Sync {
    /// Keep tools that are available, including tools that require confirmation.
    fn filter(&self, session: SessionId, turn: u64, specs: &mut Vec<norte::ToolSpec>);

    /// Request a single dispatch. Dropping this future must withdraw any prompt.
    async fn prepare(
        &self,
        session: SessionId,
        turn: u64,
        call: &ToolCallPart,
    ) -> Result<Claim, String>;
}

pub(crate) fn denied(tool: &ToolName) -> String {
    format!("`{tool}` is denied by the current tool policy")
}
