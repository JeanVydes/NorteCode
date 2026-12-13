//! Correlate one outstanding request without assuming that the runtime's
//! lifecycle events arrive before (or after) its acknowledgement.
use super::{Binding, Result};
use chrono::Utc;
use raep_client::{Client, Correlated, Delivery};
use raep_net::{Endpoint, NetworkCarrier};
use raep_types_v2::{
    AttachAccess, AttachRequest, AttachmentId, CancelRequest, ClientId, Content, ContentPart,
    Envelope, ErrorCode, Event, ExecutionId, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, Frame, FrameId, InvocationId, Message,
    MessageId, Negotiate, Request, Response, SessionId, SessionTarget, StandardErrorCode,
    StreamPosition, SubmitRequest,
};

pub(super) struct Peer {
    client: Client<NetworkCarrier>,
    observed: Option<ExecutionId>,
    terminal: Option<ExecutionOutcome>,
}

impl Peer {
    pub(super) async fn open(
        endpoint: &Endpoint,
        binding: Binding,
        session: &SessionId,
        access: AttachAccess,
        after: Option<StreamPosition>,
    ) -> Result<Self> {
        let carrier = match binding {
            Binding::WebSocket => endpoint.websocket().await?,
            Binding::HttpSse => endpoint.http_sse().await?,
        };
        let offer = Negotiate {
            client: ClientId::generate(),
            capabilities: vec![],
        };
        let mut peer = Self {
            client: Client::connect(carrier, offer, 32).await?,
            observed: None,
            terminal: None,
        };
        let mode = access.mode();
        let request = Request::Attach(AttachRequest {
            target: SessionTarget::Existing(session.clone()),
            access,
            after,
            invocation: InvocationId::generate(),
        });
        let Response::Attached(attached) = peer.exchange(request).await? else {
            return Err("attachment failed".into());
        };
        assert_eq!(attached.mode, mode);
        assert_eq!(&attached.session, session);
        Ok(peer)
    }

    fn attachment(&self) -> Result<AttachmentId> {
        Ok(self
            .client
            .attachment()
            .ok_or("not attached")?
            .attachment
            .clone())
    }

    pub(super) async fn replace(&self, endpoint: &Endpoint, binding: Binding) -> Result<Self> {
        let current = self.client.attachment().ok_or("missing controller")?;
        Self::open(
            endpoint,
            binding,
            &current.session,
            AttachAccess::ReplaceController {
                expected: current.attachment.clone(),
            },
            self.client.cursor(),
        )
        .await
    }

    async fn receive(&mut self) -> Result<Option<(FrameId, Response)>> {
        let item = self.client.receive().await?.ok_or("unexpected EOF")?;
        if let Frame::Event(event) = &item.frame {
            assert!(matches!(item.delivery, Delivery::Deliver { .. }));
            assert!(self.terminal.is_none(), "event after settlement");
            let execution = event.message.execution().ok_or("unscoped event")?;
            assert_eq!(
                self.observed.get_or_insert_with(|| execution.clone()),
                execution
            );
            if let Event::Execution(ExecutionObservationPayload {
                observation:
                    ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled { outcome }),
                ..
            }) = &event.message
            {
                self.terminal = Some(outcome.clone());
            }
            self.client.confirm_processed(&item)?;
            return Ok(None);
        }
        if let Correlated::Answer { request, .. } = item.correlation
            && let Frame::Response(response) = item.frame
        {
            return Ok(Some((request, response.message)));
        }
        Err("expected an execution event or a correlated response".into())
    }

    async fn exchange(&mut self, request: Request) -> Result<Response> {
        let frame = Envelope::new(
            FrameId::generate(),
            Utc::now().timestamp_millis(),
            (),
            request,
        );
        let id = self.client.send(frame).await?;
        loop {
            if let Some((request, response)) = self.receive().await? {
                assert_eq!(request, id);
                return Ok(response);
            }
        }
    }

    pub(super) async fn submit(&mut self) -> Result<ExecutionId> {
        let request = Request::Submit(SubmitRequest {
            attachment: self.attachment()?,
            invocation: InvocationId::generate(),
            message: Message {
                id: MessageId::generate(),
                content: Content::new(vec![ContentPart::Text("Say hello".into())])?,
            },
        });
        let Response::Accepted(receipt) = self.exchange(request).await? else {
            return Err("execution was not accepted".into());
        };
        assert!(self.terminal.is_none());
        Ok(receipt.execution)
    }

    pub(super) async fn cancel(
        &mut self,
        execution: &ExecutionId,
        invocation: &InvocationId,
    ) -> Result<()> {
        let request = self.request(execution, invocation)?;
        assert_eq!(
            self.exchange(request).await?,
            Response::CancellationRequested(execution.clone())
        );
        Ok(())
    }

    pub(super) async fn refused(
        &mut self,
        execution: &ExecutionId,
        invocation: &InvocationId,
        code: StandardErrorCode,
    ) -> Result<()> {
        let request = self.request(execution, invocation)?;
        let Response::Rejected(error) = self.exchange(request).await? else {
            return Err("unauthorized or stale cancellation accepted".into());
        };
        assert_eq!(error.code, ErrorCode::Standard(code));
        Ok(())
    }

    fn request(&self, execution: &ExecutionId, invocation: &InvocationId) -> Result<Request> {
        Ok(Request::Cancel(CancelRequest {
            attachment: self.attachment()?,
            invocation: invocation.clone(),
            execution: execution.clone(),
        }))
    }

    pub(super) async fn settled(
        &mut self,
        execution: &ExecutionId,
        outcome: ExecutionOutcome,
    ) -> Result<()> {
        while self.terminal.is_none() {
            assert!(self.receive().await?.is_none());
        }
        assert_eq!(self.observed.take().as_ref(), Some(execution));
        assert_eq!(self.terminal.take(), Some(outcome));
        Ok(())
    }

    pub(super) async fn shutdown(mut self) -> Result<()> {
        self.client.shutdown().await?;
        Ok(())
    }
}
