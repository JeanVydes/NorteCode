//! Both reconnect paths consume the same wire prefix and check the identical suffix.
use super::*;
use std::num::NonZeroUsize;

struct Cut {
    initial: Attachment,
    output: MessageAssembler,
    terminal: Processed,
    assistant_message: MessageId,
    prefix: StreamPosition,
}

async fn submit(client: &mut Connection, session: &SessionId) -> Result<Cut> {
    let initial = attach_existing(client, session).await?;
    submit_attached(client, initial, PROMPT).await
}

async fn submit_attached(
    client: &mut Connection,
    initial: Attachment,
    prompt: &str,
) -> Result<Cut> {
    let mut output = MessageAssembler::new(
        &initial,
        client.cursor().map(|p| p.sequence),
        NonZeroUsize::new(8).ok_or("zero identities")?,
        NonZeroUsize::new(16_384).ok_or("zero bytes")?,
    );
    let submit = SubmitRequest {
        attachment: initial.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text(prompt.into())])?,
        },
    };
    let (commands, mut inbox) = mpsc::channel(1);
    commands.try_send(Request::Submit(submit))?;
    let id = send_queued(client, &mut inbox).await?;
    let (terminal, assistant_message) = until_terminal(client, &id, &mut output).await?;
    let prefix = client.cursor().ok_or("no applied prefix")?;
    let Frame::Event(event) = &terminal.frame else {
        return Err("expected terminal event".into());
    };
    assert!(matches!(
        &event.message,
        Event::Execution(ExecutionObservationPayload {
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Completed { .. },
            }),
            ..
        })
    ));
    assert_eq!(event.header.metadata.position.stream, prefix.stream);
    assert_eq!(
        Some(event.header.metadata.position.sequence.get()),
        prefix.sequence.get().checked_add(1)
    );
    Ok(Cut {
        initial,
        output,
        terminal,
        assistant_message,
        prefix,
    })
}

fn observe(initial: &Attachment, after: Option<StreamPosition>) -> AttachRequest {
    AttachRequest {
        target: SessionTarget::Existing(initial.session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after,
    }
}

pub(super) async fn converse(
    client: &mut Connection,
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
) -> Result<MessageId> {
    let cut = submit(client, session).await?;
    reconnect_terminal(client, endpoint, binding, cut).await
}

async fn reconnect_terminal(
    client: &mut Connection,
    endpoint: &Endpoint,
    binding: Binding,
    cut: Cut,
) -> Result<MessageId> {
    let id = client
        .reconnect(
            binding.open(endpoint).await?,
            observe(&cut.initial, None),
            Utc::now().timestamp_millis(),
        )
        .await?;
    verify(client, &id, cut).await
}

/// Keep the first socket open until the server has exited. A fresh client
/// resumes only from the last applied position, never the unacknowledged terminal.
pub(in super::super) async fn restart_exchange<F: Future<Output = Result<Endpoint>>>(
    endpoint: &Endpoint,
    session: &SessionId,
    replace: impl FnOnce(MessageId) -> F,
) -> Result<MessageId> {
    let mut first = connect(endpoint, Binding::WebSocket).await?;
    let cut = submit(&mut first, session).await?;
    let next = replace(cut.assistant_message.clone()).await?;
    drop(first);
    let mut second = connect(&next, Binding::WebSocket).await?;
    let attach = observe(&cut.initial, Some(cut.prefix.clone()));
    let id = second.send(request(Request::Attach(attach))).await?;
    let reply = verify(&mut second, &id, cut).await?;
    second.shutdown().await?;
    Ok(reply)
}

async fn verify(client: &mut Connection, id: &FrameId, cut: Cut) -> Result<MessageId> {
    let Cut {
        initial,
        mut output,
        terminal,
        assistant_message,
        prefix,
    } = cut;
    let Response::Attached(resumed) = answer(receive(client).await?, id)? else {
        return Err("did not reattach".into());
    };
    assert_eq!(resumed.mode, AttachMode::Observer);
    assert_eq!(resumed.session, initial.session);
    assert_eq!(resumed.stream, initial.stream);
    assert_ne!(resumed.attachment, initial.attachment);
    assert_eq!(client.cursor(), Some(prefix));

    let replay = receive(client).await?;
    assert_eq!(replay.frame, terminal.frame);
    assert!(matches!(replay.delivery, Delivery::Deliver { .. }));
    let Frame::Event(event) = &replay.frame else {
        return Err("terminal not replayed".into());
    };
    assert_eq!(
        resumed.high_water,
        Some(event.header.metadata.position.sequence)
    );
    assert_unapplied(client, &event.header.metadata.position).await?;
    assert!(output.apply(&replay)?.is_none());
    confirm(client, &replay).await?;
    // Force a subsequent correlated response before shutdown so an earlier
    // rejection is not silently abandoned in the carrier's receive queue.
    let (commands, mut inbox) = mpsc::channel(1);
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

/// One controller, one processed cursor. Only the final terminal is left
/// unconfirmed so the observer must replay precisely that frame.
pub(in super::super) async fn window_exchange(
    endpoint: &Endpoint,
    session: &SessionId,
    turns: usize,
) -> Result<()> {
    let binding = Binding::HttpSse;
    let mut client = connect(endpoint, binding).await?;
    let initial = attach_existing(&mut client, session).await?;
    let mut seen = std::collections::BTreeSet::new();
    for n in 0..turns {
        let mut cut = submit_attached(&mut client, initial.clone(), &format!("window-{n}")).await?;
        let Frame::Event(event) = &cut.terminal.frame else {
            return Err("missing terminal".into());
        };
        let execution = event.message.execution().ok_or("missing execution")?;
        assert!(seen.insert(execution.as_str().to_owned()));
        if seen.len() == turns {
            reconnect_terminal(&mut client, endpoint, binding, cut).await?;
            break;
        }
        assert!(cut.output.apply(&cut.terminal)?.is_none());
        confirm(&mut client, &cut.terminal).await?;
    }
    assert_eq!(seen.len(), turns);
    client.shutdown().await?;
    Ok(())
}
