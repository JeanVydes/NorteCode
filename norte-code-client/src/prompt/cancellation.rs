//! Single, generation-local cancellation. A receipt is not a terminal.
use super::{
    Attachment, CancelSafeRead, Client, FrameId, InvocationId, NetworkError, Processed,
    PromptError, Request, Response, Result, next, request, response,
};
use raep_types_v2::{CancelRequest, ExecutionId};
use std::{future::poll_fn, pin::Pin, task::Poll};

pub(super) struct Cancellation<F> {
    signal: Pin<Box<F>>,
    execution: Option<ExecutionId>,
    sent: Option<FrameId>,
    resolved: bool,
}

impl<F: Future<Output = ()>> Cancellation<F> {
    pub(super) fn new(signal: F) -> Self {
        Self {
            signal: Box::pin(signal),
            execution: None,
            sent: None,
            resolved: false,
        }
    }

    pub(super) fn accept(&mut self, execution: ExecutionId) {
        self.execution = Some(execution);
    }

    pub(super) fn accepted(&self) -> bool {
        self.execution.is_some()
    }

    pub(super) fn receipt(&mut self, item: Processed) -> Result<()> {
        let id = self.sent.as_ref().ok_or(PromptError::OutcomeUnknown)?;
        // raep-client has already correlated both the request and execution.
        // A lost lease or refused cancellation is never a cancelled result.
        if self.resolved || !matches!(response(item, id)?, Response::CancellationRequested(_)) {
            return Err(PromptError::OutcomeUnknown);
        }
        self.resolved = true;
        Ok(())
    }

    pub(super) async fn receive<C: CancelSafeRead<Error = NetworkError>>(
        &mut self,
        client: &mut Client<C>,
        binding: &Attachment,
        original_controller: bool,
        remaining: &mut usize,
    ) -> Result<Option<Processed>> {
        if original_controller
            && self.sent.is_none()
            && let Some(execution) = self.execution.as_ref()
        {
            // Only receive_selectable can be dropped here. Never interrupt
            // a write, replay attachment, or the terminal application.
            let received = {
                let mut receive = std::pin::pin!(next(client, remaining));
                poll_fn(|cx| {
                    if self.signal.as_mut().poll(cx).is_ready() {
                        return Poll::Ready(None);
                    }
                    receive.as_mut().poll(cx).map(Some)
                })
                .await
            };
            if let Some(result) = received {
                return result;
            }
            let cancel = CancelRequest {
                attachment: binding.attachment.clone(),
                invocation: InvocationId::generate(),
                execution: execution.clone(),
            };
            self.sent = Some(
                client
                    .send(request(Request::Cancel(cancel)))
                    .await
                    .map_err(|_| PromptError::OutcomeUnknown)?,
            );
        }
        next(client, remaining).await
    }
}
