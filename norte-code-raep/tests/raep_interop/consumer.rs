//! Wire-only witness: a single owner uses the public RAEP client, not host internals.
use std::num::NonZeroUsize;

use chrono::Utc;
use raep_client::{Client, Correlated, Delivery, MessageAssembler, Processed};
use raep_net::{Endpoint, NetworkCarrier};
use raep_types::{
    AttachAccess, AttachMode, AttachRequest, Attachment, ClientId, Content, ContentPart,
    DetachRequest, DiscoverRequest, Envelope, Event, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, Frame, FrameId, InvocationId, Message,
    MessageId, Negotiate, Request, Response, SessionId, SessionTarget, StreamPosition,
    SubmitRequest,
};
use raep_types_v2 as raep_types;
use tokio::sync::mpsc;

pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Connection = Client<NetworkCarrier>;

pub(super) const PROMPT: &str = "Name a warm drink.";
pub(super) const REPLY: &str = "Café con leche.";

#[derive(Clone, Copy, Debug)]
pub(super) enum Binding {
    WebSocket,
    HttpSse,
}

impl Binding {
    async fn open(self, endpoint: &Endpoint) -> Result<NetworkCarrier> {
        Ok(match self {
            Self::WebSocket => endpoint.websocket().await?,
            Self::HttpSse => endpoint.http_sse().await?,
        })
    }
}

pub(super) async fn round_trip(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
) -> Result<MessageId> {
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![],
    };
    let mut client = Client::connect(binding.open(endpoint).await?, offer, 32).await?;
    let result = converse(&mut client, endpoint, binding, session).await;
    client.shutdown().await?;
    result
}

fn request(message: Request) -> Envelope<Request> {
    Envelope::new(
        FrameId::generate(),
        Utc::now().timestamp_millis(),
        (),
        message,
    )
}

async fn receive(client: &mut Connection) -> Result<Processed> {
    let item = client
        .receive_selectable()
        .await?
        .ok_or("premature end of stream")?;
    if let Frame::Response(answer) = &item.frame
        && let Response::Rejected(error) = &answer.message
    {
        return Err(format!("request rejected: {:?}", error.code).into());
    }
    Ok(item)
}

fn answer(item: Processed, id: &FrameId) -> Result<Response> {
    if let Correlated::Answer { request, .. } = item.correlation
        && &request == id
        && let Frame::Response(response) = item.frame
    {
        return Ok(response.message);
    }
    Err("expected the correlated reply".into())
}

async fn attach_existing(client: &mut Connection, session: &SessionId) -> Result<Attachment> {
    let discover = client
        .send(request(Request::Discover(DiscoverRequest {})))
        .await?;
    let Response::Discovery(catalog) = answer(receive(client).await?, &discover)? else {
        return Err("missing discovery".into());
    };
    if catalog.agents.len() != 1 {
        return Err("expected just the configured fixture agent".into());
    }
    let attach = AttachRequest {
        target: SessionTarget::Existing(session.clone()),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    };
    let id = client.send(request(Request::Attach(attach))).await?;
    let Response::Attached(initial) = answer(receive(client).await?, &id)? else {
        return Err("did not attach".into());
    };
    assert_eq!(&initial.session, session);
    assert_eq!(initial.mode, AttachMode::Controller);
    Ok(initial)
}

// The stream is idle before submission and after settlement. Poll the read
// first so a queued command actually cancels a pending read on each carrier.
async fn send_queued(
    client: &mut Connection,
    commands: &mut mpsc::Receiver<Request>,
) -> Result<FrameId> {
    let command = tokio::select! {
        biased;
        incoming = receive(client) => {
            let item = incoming?;
            return Err(format!("unexpected idle delivery: {:?}", item.delivery).into());
        },
        command = commands.recv() => command.ok_or("command channel closed")?,
    };
    // Only reads are cancel safe. The same owner finishes every write.
    Ok(client.send(request(command)).await?)
}

async fn assert_unapplied(client: &mut Connection, position: &StreamPosition) -> Result<()> {
    assert_ne!(client.cursor().as_ref(), Some(position));
    assert!(
        client
            .acknowledge_confirmed(Utc::now().timestamp_millis())
            .await?
            .is_none(),
        "delivery alone must not advance the cumulative ACK"
    );
    Ok(())
}

async fn confirm(client: &mut Connection, item: &Processed) -> Result<()> {
    let Frame::Event(event) = &item.frame else {
        return Err("expected an applied event".into());
    };
    client.confirm_processed(item)?;
    assert_eq!(
        client.cursor().as_ref(),
        Some(&event.header.metadata.position)
    );
    client
        .acknowledge_confirmed(Utc::now().timestamp_millis())
        .await?
        .ok_or("missing ACK")?;
    Ok(())
}

// Live events and their admission receipt can arrive in either order. Deliberately
// stop *before* applying the terminal, even if the receipt is still outstanding.
async fn until_terminal(
    client: &mut Connection,
    id: &FrameId,
    output: &mut MessageAssembler,
) -> Result<(Frame, MessageId)> {
    let mut accepted = None;
    let mut observed = None;
    let mut replied = None;
    let mut terminal = None;
    loop {
        let item = receive(client).await?;
        match &item.frame {
            Frame::Response(_) if accepted.is_none() => {
                let Response::Accepted(receipt) = answer(item, id)? else {
                    return Err("no execution receipt".into());
                };
                accepted = Some(receipt.execution);
            }
            Frame::Event(event)
                if terminal.is_none() && matches!(item.delivery, Delivery::Deliver { .. }) =>
            {
                let execution = event.message.execution().ok_or("unscoped observation")?;
                assert_eq!(observed.get_or_insert_with(|| execution.clone()), execution);
                assert_unapplied(client, &event.header.metadata.position).await?;
                if event.message.is_terminal() {
                    terminal = Some(item.frame);
                } else {
                    if let Some(message) = output.apply(&item)? {
                        assert!(replied.is_none(), "duplicate completed message");
                        assert_eq!(
                            message.value.content.as_slice(),
                            &[ContentPart::Text(REPLY.into())]
                        );
                        replied = Some(message.value.id);
                    }
                    confirm(client, &item).await?;
                }
            }
            _ => return Err(format!("unexpected submission delivery: {:?}", item.delivery).into()),
        }
        if let Some(receipt) = &accepted
            && let Some(frame) = terminal.take()
        {
            assert_eq!(Some(receipt), observed.as_ref());
            return Ok((
                frame,
                replied.ok_or("execution settled without a complete reply")?,
            ));
        }
    }
}

async fn converse(
    client: &mut Connection,
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
) -> Result<MessageId> {
    let initial = attach_existing(client, session).await?;
    let mut output = MessageAssembler::new(
        &initial,
        None,
        NonZeroUsize::new(8).ok_or("zero identities")?,
        NonZeroUsize::new(16_384).ok_or("zero bytes")?,
    );
    let submit = SubmitRequest {
        attachment: initial.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text(PROMPT.into())])?,
        },
    };
    let (commands, mut inbox) = mpsc::channel(1);
    commands.try_send(Request::Submit(submit))?;
    let id = send_queued(client, &mut inbox).await?;
    let (terminal, assistant_message) = until_terminal(client, &id, &mut output).await?;
    let prefix = client.cursor().ok_or("no applied prefix")?;
    let attach = AttachRequest {
        target: SessionTarget::Existing(initial.session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: None,
    };
    let id = client
        .reconnect(
            binding.open(endpoint).await?,
            attach,
            Utc::now().timestamp_millis(),
        )
        .await?;
    let Response::Attached(resumed) = answer(receive(client).await?, &id)? else {
        return Err("did not reattach".into());
    };
    assert_eq!(resumed.mode, AttachMode::Observer);
    assert_eq!(resumed.session, initial.session);
    assert_eq!(resumed.stream, initial.stream);
    assert_ne!(resumed.attachment, initial.attachment);
    assert_eq!(client.cursor(), Some(prefix));

    let replay = receive(client).await?;
    assert_eq!(replay.frame, terminal);
    assert!(matches!(replay.delivery, Delivery::Deliver { .. }));
    let Frame::Event(event) = &replay.frame else {
        return Err("terminal not replayed".into());
    };
    assert_eq!(
        resumed.high_water,
        Some(event.header.metadata.position.sequence)
    );
    assert!(matches!(
        &event.message,
        Event::Execution(ExecutionObservationPayload {
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Completed { .. },
            }),
            ..
        })
    ));
    assert_unapplied(client, &event.header.metadata.position).await?;
    assert!(output.apply(&replay)?.is_none());
    confirm(client, &replay).await?;
    // Force a subsequent correlated response before shutdown so an earlier
    // rejection is not silently abandoned in the carrier's receive queue.
    commands.try_send(Request::Detach(DetachRequest {
        attachment: resumed.attachment.clone(),
    }))?;
    let id = send_queued(client, &mut inbox).await?;
    assert_eq!(
        answer(receive(client).await?, &id)?,
        Response::Detached(resumed.attachment)
    );
    Ok(assistant_message)
}
