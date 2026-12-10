//! Context-sensitive output token budget for an already assembled request.
use norte::domain::message::Message;
pub(super) const CONTEXT_SAFETY_MARGIN: u64 = 4096;
const MIN_CONTEXT_SAFE_OUTPUT: u64 = 512;

pub(super) fn context_safe_output(
    requested: Option<u64>,
    max_context: Option<u64>,
    messages: &[Message],
    tools: &[norte::tool::ToolSpec],
) -> Option<u64> {
    let requested = requested?;
    let Some(max_context) = max_context else {
        return Some(requested);
    };
    let prompt_bytes = serde_json::to_vec(&(messages, tools)).unwrap_or_default();
    let budget = max_context.saturating_sub(CONTEXT_SAFETY_MARGIN);
    let available = budget.saturating_sub((prompt_bytes.len() as u64).div_ceil(4));
    // The prompt estimate is intentionally approximate. Near or beyond the
    // context limit, do not turn that estimate into a tiny output cap that can
    // make an otherwise usable continuation fail at the provider.
    Some(if available < MIN_CONTEXT_SAFE_OUTPUT {
        requested
    } else {
        requested.min(available)
    })
}
