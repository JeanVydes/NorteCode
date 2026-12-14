//! Faults on either side of the same Client. No test peer replays a submit.
use super::*;

#[path = "replay_state.rs"]
mod replay_state;

pub(super) fn end(cut: Cut) -> Io<Option<Frame>> {
    match cut {
        Cut::Eof => Ok(None),
        Cut::Protocol => Err(NetworkError::Protocol),
        Cut::Capacity => Err(NetworkError::Capacity),
        Cut::Rejected => Err(NetworkError::Rejected(Box::new(ProtocolError::new(
            ErrorCode::Standard(StandardErrorCode::Unauthorized),
            "rejected",
        )))),
        _ => Err(NetworkError::Interrupted),
    }
}

fn message() -> MessageId {
    MessageId::new("assistant").unwrap()
}

impl Script<'_> {
    pub(super) fn exchange(&mut self, request: Envelope<Request>) {
        let Case::Cut(cut) = self.case else {
            panic!("not a recovery case")
        };
        let id = request.header.id;
        match request.message {
            Request::Attach(attach) => {
                assert_eq!(
                    attach.target,
                    SessionTarget::Existing(self.binding.session.clone())
                );
                let observer = self.binding.mode == AttachMode::Observer;
                assert_eq!(
                    attach.access,
                    if observer {
                        AttachAccess::Observe
                    } else {
                        AttachAccess::AcquireController
                    }
                );
                assert!(self.trace.attach.replace(attach).is_none());
                self.queue
                    .push_back(reply(id, Response::Attached(self.binding.clone())));
                if observer && cut != Cut::SecondLoss {
                    if matches!(cut, Cut::BeforeEvent | Cut::ChangedStream) {
                        self.prefix();
                    }
                    if cut != Cut::TerminalOnly {
                        self.suffix();
                    }
                    self.finish();
                }
            }
            Request::Submit(input) => {
                assert_eq!(self.binding.mode, AttachMode::Controller);
                assert_eq!(input.attachment, self.binding.attachment);
                self.trace.inputs.push(input.message);
                if cut == Cut::NoReceipt {
                    return;
                }
                let accepted = ExecutionAccepted {
                    execution: self.execution.clone(),
                };
                self.queue
                    .push_back(reply(id, Response::Accepted(accepted)));
                if matches!(cut, Cut::BeforeEvent | Cut::ChangedStream) {
                    return;
                }
                if cut == Cut::Gap {
                    self.suffix();
                    return;
                }
                self.prefix();
                if cut == Cut::TerminalOnly {
                    self.suffix();
                }
                if cut == Cut::Budget {
                    let duplicate = self.queue.back().unwrap().clone();
                    self.queue
                        .extend(std::iter::repeat_n(duplicate, MAX_FRAMES.saturating_sub(6)));
                }
            }
            _ => panic!("unexpected command during recovery"),
        }
    }

    fn observe(&mut self, n: u64, value: MessageEvent) {
        self.event(
            n,
            Event::Message(Observed {
                execution: self.execution.clone(),
                value,
            }),
        );
    }

    fn prefix(&mut self) {
        self.observe(1, MessageEvent::Opened(message()));
        self.observe(
            2,
            MessageEvent::PartAdded(PartAdded {
                message: message(),
                index: 0,
                part: ContentPart::Text("caf".into()),
            }),
        );
    }

    fn suffix(&mut self) {
        self.observe(
            3,
            MessageEvent::PartDelta(PartDelta {
                message: message(),
                index: 0,
                offset: 3,
                text: "é".into(),
            }),
        );
        self.observe(4, MessageEvent::Closed(message()));
    }

    fn finish(&mut self) {
        self.event(
            5,
            Event::Execution(ExecutionObservationPayload {
                execution_id: self.execution.clone(),
                observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                    outcome: ExecutionOutcome::Completed { stop_reason: None },
                }),
            }),
        );
    }
}

fn carriers<'a>(
    cut: Cut,
    initial: &'a mut Trace,
    resumed: &'a mut Trace,
) -> (Script<'a>, Script<'a>) {
    let session = SessionId::generate();
    let controller = Attachment {
        session: session.clone(),
        stream: StreamId::generate(),
        attachment: AttachmentId::generate(),
        mode: AttachMode::Controller,
        high_water: None,
    };
    let mut observer = controller.clone();
    observer.high_water = Sequence::new(5);
    observer.mode = AttachMode::Observer;
    if cut != Cut::ReusedAttachment {
        observer.attachment = AttachmentId::generate();
    }
    if cut == Cut::ChangedStream {
        observer.stream = StreamId::generate();
    }
    let execution = ExecutionId::generate();
    let connection = ConnectionId::generate();
    let first = Script {
        case: Case::Cut(cut),
        trace: initial,
        queue: VecDeque::from([hello()]),
        binding: controller,
        execution: execution.clone(),
        connection: connection.clone(),
    };
    let second = Script {
        case: Case::Cut(cut),
        trace: resumed,
        queue: VecDeque::from([hello()]),
        binding: observer,
        execution: if cut == Cut::WrongExecution {
            ExecutionId::generate()
        } else {
            execution
        },
        connection: if cut == Cut::ReusedConnection {
            connection
        } else {
            ConnectionId::generate()
        },
    };
    (first, second)
}

async fn exercise(cut: Cut) -> (Result<Observed<Message>>, Trace, Trace, bool) {
    let mut initial = Trace::default();
    let mut resumed = Trace::default();
    let mut opened = false;
    let (first, second) = carriers(cut, &mut initial, &mut resumed);
    let controller = first.binding.clone();
    let session = controller.session.clone();
    let execution = first.execution.clone();
    let replacement = async {
        opened = true;
        Some(second)
    };
    let result = run(
        ready(Some(first)),
        replacement,
        &session,
        &mut Progress::Start,
        INPUT,
        |_| std::future::ready(true),
    )
    .await;
    assert_eq!(initial.inputs.len(), 1);
    assert_eq!(resumed.inputs, [] as [Message; 0]);
    assert_eq!(initial.attach.as_ref().unwrap().after, None);
    if let Some(attach) = &resumed.attach {
        assert_eq!(initial.client, resumed.client);
        let sequence = match cut {
            Cut::BeforeEvent | Cut::ChangedStream => None,
            Cut::TerminalOnly => Sequence::new(4),
            _ => Sequence::new(2),
        };
        assert_eq!(
            attach.after,
            sequence.map(|sequence| StreamPosition {
                stream: controller.stream,
                sequence
            })
        );
    }
    if let Ok(reply) = &result {
        assert_eq!(reply.execution, execution);
        assert_eq!(reply.value.id, message());
        assert_eq!(
            reply.value.content.as_slice(),
            &[ContentPart::Text("café".into())]
        );
    }
    (result, initial, resumed, opened)
}

#[tokio::test]
async fn one_observer_resumes_partial_or_closed_output_without_resubmitting() {
    for cut in [
        Cut::Prefix,
        Cut::Eof,
        Cut::Ack,
        Cut::BeforeEvent,
        Cut::TerminalOnly,
    ] {
        let (result, first, second, opened) = exercise(cut).await;
        assert!(result.is_ok(), "{cut:?}");
        assert!(opened && second.attach.is_some());
        assert_eq!(first.ack_failed, cut == Cut::Ack);
        match cut {
            Cut::BeforeEvent => assert_eq!(second.acks, [1, 2, 3, 4, 5]),
            Cut::TerminalOnly => assert_eq!(second.acks, [5]),
            _ => assert_eq!(second.acks, [3, 4, 5]),
        }
    }
}

#[tokio::test]
async fn loss_before_receipt_or_invalid_input_does_not_poll_the_replacement() {
    for cut in [
        Cut::NoReceipt,
        Cut::Protocol,
        Cut::Capacity,
        Cut::Rejected,
        Cut::Gap,
    ] {
        let (result, _, _, opened) = exercise(cut).await;
        assert_eq!(result, Err(PromptError::OutcomeUnknown), "{cut:?}");
        assert!(!opened);
    }
}

#[tokio::test]
async fn resumed_output_requires_an_exact_new_binding_and_one_shared_budget() {
    for cut in [
        Cut::ChangedStream,
        Cut::ReusedConnection,
        Cut::ReusedAttachment,
        Cut::WrongExecution,
        Cut::SecondLoss,
        Cut::Shutdown,
        Cut::Budget,
    ] {
        let (result, _, second, opened) = exercise(cut).await;
        assert_eq!(result, Err(PromptError::OutcomeUnknown), "{cut:?}");
        assert!(opened);
        if cut == Cut::Shutdown {
            assert!(second.client.is_none());
        } else {
            assert!(second.attach.is_some());
        }
        if cut != Cut::Budget {
            assert_eq!(second.acks, [] as [u64; 0]);
        }
    }
}

#[tokio::test]
async fn observer_recovery_never_polls_cancel_on_a_lost_generation() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let mut initial = Trace::default();
    let mut resumed = Trace::default();
    let (first, second) = carriers(Cut::BeforeEvent, &mut initial, &mut resumed);
    let session = first.binding.session.clone();
    let replaced = Arc::new(AtomicBool::new(false));
    let marker = Arc::clone(&replaced);
    let replacement = async move {
        marker.store(true, Ordering::SeqCst);
        Some(second)
    };
    let cancel = std::future::poll_fn(|_| {
        assert!(
            !replaced.load(Ordering::SeqCst),
            "an observer cannot request cancellation"
        );
        std::task::Poll::Pending
    });
    let result = crate::prompt::dialogue::run_cancellable(
        ready(Some(first)),
        replacement,
        &session,
        &mut Progress::Start,
        INPUT,
        |_| ready(true),
        cancel,
    )
    .await;
    assert!(result.is_ok());
    assert!(replaced.load(Ordering::SeqCst));
    assert!(initial.cancel_invocation.is_none() && resumed.cancel_invocation.is_none());
    assert_eq!(initial.inputs.len(), 1);
    assert_eq!(resumed.inputs, [] as [Message; 0]);
}
