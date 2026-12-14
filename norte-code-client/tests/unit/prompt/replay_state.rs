//! In-process projection boundary only, not a restart or durable recovery test.
use super::*;
use raep_client::AssemblyError;
use raep_types_v2::Negotiate;

async fn submit_once(
    client: &mut Client<Script<'_>>,
    binding: &Attachment,
    remaining: &mut usize,
) -> ExecutionId {
    let input = SubmitRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text(INPUT.into())]).unwrap(),
        },
    };
    let id = client.send(request(Request::Submit(input))).await.unwrap();
    let item = next(client, remaining).await.unwrap().unwrap();
    let Response::Accepted(receipt) = response(item, &id).unwrap() else {
        panic!("expected correlated acceptance");
    };
    receipt.execution
}

#[tokio::test]
async fn a_confirmed_position_does_not_rebuild_an_open_message() {
    let mut initial = Trace::default();
    let mut resumed = Trace::default();
    let (first, second) = carriers(Cut::Prefix, &mut initial, &mut resumed);
    let session = first.binding.session.clone();
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![],
    };
    let mut client = Client::connect(first, offer, WINDOW).await.unwrap();
    let mut remaining = MAX_FRAMES;
    let (controller, mut retained) = attach(&mut client, &session, None, &mut remaining)
        .await
        .unwrap();
    let execution = submit_once(&mut client, &controller, &mut remaining).await;
    for _ in 0..2 {
        let item = next(&mut client, &mut remaining).await.unwrap().unwrap();
        assert_eq!(retained.apply(&item), Ok(None));
        client.confirm_processed(&item).unwrap();
    }
    let prefix = client.cursor().unwrap();
    assert_eq!(prefix.sequence.get(), 2);
    client.acknowledge_confirmed(1).await.unwrap().unwrap();
    assert!(next(&mut client, &mut remaining).await.unwrap().is_none());
    let mut replacement = Some(ready(Some(second)));
    resume(&mut client, &controller, &mut replacement, &mut remaining)
        .await
        .unwrap();
    let mut fresh = MessageAssembler::new(
        client.attachment().unwrap(),
        Some(prefix.sequence),
        NonZeroUsize::MIN,
        NonZeroUsize::new(64 * 1024).unwrap(),
    );
    // Same delivery, stream, execution and cursor. Only the retained projection
    // saw the opening and the initial UTF-8 bytes of the part.
    let delta = next(&mut client, &mut remaining).await.unwrap().unwrap();
    assert_eq!(fresh.apply(&delta), Err(AssemblyError::Lifecycle));
    assert_eq!(retained.apply(&delta), Ok(None));
    client.confirm_processed(&delta).unwrap();
    let close = next(&mut client, &mut remaining).await.unwrap().unwrap();
    let output = retained.apply(&close).unwrap().unwrap();
    assert_eq!(output.execution, execution);
    assert_eq!(output.value.id, message());
    assert_eq!(
        output.value.content.as_slice(),
        &[ContentPart::Text("café".into())]
    );
    client.confirm_processed(&close).unwrap();
    let terminal = next(&mut client, &mut remaining).await.unwrap().unwrap();
    assert!(
        matches!(&terminal.frame, Frame::Event(e) if e.message.is_terminal() && e.message.execution() == Some(&execution))
    );
    assert_eq!(retained.apply(&terminal), Ok(None));
    client.confirm_processed(&terminal).unwrap();
    client.acknowledge_confirmed(2).await.unwrap().unwrap();
    drop(client);
    drop(replacement);
    assert_eq!(initial.acks, [2]);
    assert_eq!(resumed.attach.unwrap().after, Some(prefix));
    assert_eq!(resumed.acks, [5]);
    assert_eq!(initial.inputs.len(), 1);
    assert_eq!(resumed.inputs, Vec::new());
}
