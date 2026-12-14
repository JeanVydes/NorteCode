//! Application is asynchronous and distinct from private assembly and ACK.
use super::*;

pub(super) async fn exercise(
    case: Case,
    input: &str,
    accept: bool,
) -> (Result<Observed<Message>>, Trace) {
    let mut trace = Trace::default();
    let session = SessionId::generate();
    let hello = hello();
    let binding = Attachment {
        attachment: AttachmentId::generate(),
        session: session.clone(),
        stream: StreamId::generate(),
        high_water: match case {
            Case::OpenText => Sequence::new(3),
            Case::OpenOther | Case::History | Case::Gap => Sequence::new(4),
            _ => None,
        },
        mode: if case == Case::Observer {
            AttachMode::Observer
        } else {
            AttachMode::Controller
        },
    };
    let steps = trace.steps.clone();
    let script = Script {
        case,
        trace: &mut trace,
        execution: ExecutionId::generate(),
        connection: ConnectionId::generate(),
        queue: VecDeque::from([hello]),
        binding,
    };
    let result = run(
        ready(Some(script)),
        async { panic!("unexpected reattachment") },
        &session,
        input,
        async move |reply: &Observed<Message>| {
            tokio::task::yield_now().await;
            steps
                .lock()
                .unwrap()
                .push(Step::Apply(reply.value.id.clone()));
            accept
        },
    )
    .await;
    (result, trace)
}

#[tokio::test]
async fn late_acceptance_precedes_application_and_terminal_ack() {
    let (reply, trace) = exercise(Case::Late, INPUT, true).await;
    let message = reply.unwrap().value;
    assert_eq!(
        message.content.as_slice(),
        &[ContentPart::Text("Café".into())]
    );
    assert_eq!(
        trace.steps.lock().unwrap().as_slice(),
        &[Step::Accepted, Step::Apply(message.id), Step::Ack(4)]
    );
}

#[tokio::test]
async fn refusal_never_confirms_the_terminal_or_reopens() {
    for (case, prefix) in [(Case::Normal, vec![1, 2, 3]), (Case::Late, vec![])] {
        let (result, trace) = exercise(case, INPUT, false).await;
        assert_eq!(result, Err(PromptError::OutcomeUnknown));
        assert_eq!(trace.acks, prefix);
        assert_eq!(trace.inputs.len(), 1);
        assert!(trace.closed);
        assert!(matches!(
            trace.steps.lock().unwrap().last(),
            Some(Step::Apply(_))
        ));
    }
}

#[tokio::test]
async fn applied_answer_survives_failed_terminal_ack_and_shutdown() {
    let (result, trace) = exercise(Case::FinalAckFails, INPUT, true).await;
    let message = result.unwrap().value;
    assert!(trace.ack_failed && trace.closed);
    assert_eq!(trace.inputs.len(), 1);
    assert_eq!(
        trace.steps.lock().unwrap().as_slice(),
        &[
            Step::Accepted,
            Step::Ack(1),
            Step::Ack(2),
            Step::Ack(3),
            Step::Apply(message.id),
            Step::Ack(4)
        ]
    );
}

#[tokio::test]
async fn unsuccessful_or_uncorrelated_executions_never_reach_application() {
    for case in [
        Case::Failed,
        Case::Cancelled,
        Case::Mismatch,
        Case::Lost,
        Case::Incomplete,
    ] {
        let (result, trace) = exercise(case, INPUT, false).await;
        assert!(result.is_err());
        assert!(
            !trace
                .steps
                .lock()
                .unwrap()
                .iter()
                .any(|step| matches!(step, Step::Apply(_)))
        );
    }
}
