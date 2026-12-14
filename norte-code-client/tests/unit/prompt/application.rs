//! Application is asynchronous and distinct from private assembly and ACK.
use super::*;

pub(super) async fn exercise(
    case: Case,
    input: &str,
    accept: bool,
) -> (Result<Observed<Message>>, Trace) {
    let (result, trace) = turn(
        case,
        input,
        accept,
        &SessionId::generate(),
        StreamId::generate(),
        &mut Progress::Start,
    )
    .await;
    assert!(trace.attach.as_ref().is_none_or(|a| a.after.is_none()));
    (result, trace)
}

async fn turn(
    case: Case,
    input: &str,
    accept: bool,
    session: &SessionId,
    stream: StreamId,
    progress: &mut Progress,
) -> (Result<Observed<Message>>, Trace) {
    let mut trace = Trace::default();
    let hello = hello();
    let binding = Attachment {
        attachment: AttachmentId::generate(),
        session: session.clone(),
        stream,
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
    let signal = matches!(
        case,
        Case::CancelRequested | Case::CancelRace | Case::CancelDenied | Case::CancelMismatch
    );
    let script = Script {
        case,
        trace: &mut trace,
        execution: ExecutionId::generate(),
        connection: ConnectionId::generate(),
        queue: VecDeque::from([hello]),
        binding,
    };
    let result = crate::prompt::dialogue::run_cancellable(
        ready(Some(script)),
        async { panic!("unexpected reattachment") },
        session,
        progress,
        input,
        move |reply: Observed<Message>| async move {
            tokio::task::yield_now().await;
            steps.lock().unwrap().push(Step::Apply(reply.value.id));
            accept
        },
        async move {
            if !signal {
                std::future::pending::<()>().await;
            }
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

#[tokio::test]
async fn next_controller_uses_only_the_application_confirmed_terminal() {
    for replaced in [false, true] {
        let mut progress = Progress::Start;
        let session = SessionId::generate();
        let stream = StreamId::generate();
        let (first, trace) = turn(
            Case::Normal,
            INPUT,
            true,
            &session,
            stream.clone(),
            &mut progress,
        )
        .await;
        first.unwrap();
        assert!(trace.attach.unwrap().after.is_none());
        let (invalid, _) = turn(
            Case::Normal,
            " ",
            true,
            &session,
            stream.clone(),
            &mut progress,
        )
        .await;
        assert_eq!(invalid, Err(PromptError::Input));
        let next = if replaced {
            StreamId::generate()
        } else {
            stream.clone()
        };
        let (second, trace) = turn(Case::History, INPUT, true, &session, next, &mut progress).await;
        assert_eq!(
            trace.attach.unwrap().after,
            Some(StreamPosition {
                stream,
                sequence: Sequence::new(4).unwrap(),
            })
        );
        if replaced {
            assert_eq!(second, Err(PromptError::Attach));
            assert_eq!(trace.inputs, Vec::new());
            assert!(matches!(progress, Progress::Closed));
        } else {
            second.unwrap();
            assert_eq!(trace.inputs.len(), 1);
            assert_eq!(trace.acks, [5, 6, 7, 8]);
        }
    }
}

#[tokio::test]
async fn dropping_at_application_closes_the_dialogue_before_another_send() {
    let mut progress = Progress::Start;
    let session = SessionId::generate();
    let stream = StreamId::generate();
    // Every carrier operation is ready; the first suspension is yield_now in apply.
    {
        let mut sending = Box::pin(turn(
            Case::Normal,
            INPUT,
            true,
            &session,
            stream.clone(),
            &mut progress,
        ));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(sending.as_mut().poll(&mut cx).is_pending());
    }
    let (result, trace) = turn(Case::Normal, INPUT, true, &session, stream, &mut progress).await;
    assert_eq!(result, Err(PromptError::OutcomeUnknown));
    assert!(trace.client.is_none() && trace.inputs.is_empty());
}

#[tokio::test]
async fn cancel_requires_exact_accepted_execution_and_terminal_outcome() {
    for case in [
        Case::CancelRequested,
        Case::CancelRace,
        Case::CancelDenied,
        Case::CancelMismatch,
    ] {
        let (result, trace) = exercise(case.clone(), INPUT, true).await;
        assert!(trace.accepted && trace.cancel_invocation.is_some());
        assert_eq!(trace.inputs.len(), 1);
        if case == Case::CancelRace {
            assert!(result.is_ok(), "a cancellation receipt is not settlement");
            assert_eq!(trace.acks.last(), Some(&4));
        } else if case == Case::CancelRequested {
            assert_eq!(result, Err(PromptError::Cancelled));
            assert_eq!(trace.acks.last(), Some(&4));
        } else {
            assert_eq!(result, Err(PromptError::OutcomeUnknown));
            assert_eq!(trace.acks, [] as [u64; 0]);
        }
    }
}
