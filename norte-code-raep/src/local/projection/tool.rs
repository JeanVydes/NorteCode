//! A started call is a runtime cycle, not proof of approval or an external effect.
//! Never serialize arguments, results, provider identifiers or refusal details.
use raep_ports::RuntimeError;
use raep_types_v2::{
    Content, ContentPart, ErrorCode, Event, ExecutionId, Observed, ProtocolError,
    StandardErrorCode, ToolCallId, ToolObservation, ToolResult, ToolSettlement,
};

pub(super) fn status(
    execution: &ExecutionId,
    call: norte::CallId,
    failed: Option<bool>,
) -> Result<Event, RuntimeError> {
    let id = ToolCallId::new(call.to_string()).map_err(|_| super::unknown())?;
    let value = if let Some(failed) = failed {
        let result = if failed {
            ToolResult::Failed(ProtocolError::new(
                ErrorCode::Standard(StandardErrorCode::BackendFailure),
                "Tool call failed; details withheld.",
            ))
        } else {
            ToolResult::Success(
                Content::new(vec![ContentPart::Text(
                    "Tool call completed; output withheld.".into(),
                )])
                .map_err(|_| super::unknown())?,
            )
        };
        ToolObservation::Settled(ToolSettlement { id, result })
    } else {
        ToolObservation::Started(id)
    };
    Ok(Event::Tool(Observed {
        execution: execution.clone(),
        value,
    }))
}
