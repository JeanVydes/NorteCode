//! Reject side-effecting model output before the accumulator can surface a call,
//! commit it, or ingest media. Inside telemetry so rejection records an error,
//! not an interrupted stream. The request and all accepted events are unchanged.
use futures_util::StreamExt;
use norte::{
    Continuation, Error, FinishReason, Layer, LayerContext, ModelRequest, ModelStream, Part,
    StreamEvent,
};

/// One generation on the accepted, tool-free input path only.
#[derive(Clone, Copy)]
pub(in crate::service) struct SubmittedText;

#[async_trait::async_trait]
impl Layer for SubmittedText {
    fn name(&self) -> &'static str {
        "submitted-text"
    }

    async fn wrap(
        &self,
        context: &LayerContext,
        request: ModelRequest,
        next: &dyn Continuation,
    ) -> norte::Result<ModelStream> {
        let stream = next.call(context, request).await?;
        Ok(Box::pin(stream.map(|item| item.and_then(check_event))))
    }
}

fn check_event(event: StreamEvent) -> norte::Result<StreamEvent> {
    match event {
        StreamEvent::ToolCallStart { .. }
        | StreamEvent::ToolCallDelta { .. }
        | StreamEvent::ToolCallDone { .. }
        | StreamEvent::ProviderToolCall { .. }
        | StreamEvent::ProviderToolResult { .. }
        | StreamEvent::MediaStart { .. }
        | StreamEvent::MediaMetadata { .. }
        | StreamEvent::MediaChunk { .. }
        | StreamEvent::Part {
            part:
                Part::ToolCall(_)
                | Part::ToolResult(_)
                | Part::ProviderToolCall(_)
                | Part::ProviderToolResult(_)
                | Part::Media(_),
            ..
        }
        | StreamEvent::Finish(FinishReason::ToolCalls) => Err(Error::Other(
            "model returned tools or media for a text-only input".into(),
        )),
        _ => Ok(event),
    }
}
