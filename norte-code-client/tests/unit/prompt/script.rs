//! Scripted carrier: exercise the real RAEP client and assembler, not a second decoder.
use super::*;
use raep_client::Carrier;
use raep_types_v2::{
    AttachmentId, CapabilitySet, ConnectionId, Control, Correlation, Event, EventPosition,
    ExecutionAccepted, ExecutionId, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, Hello, HelloLimits, MessageEvent, PartAdded,
    PartDelta, ProtocolError, Sequence, StreamId, StreamPosition, Welcome,
};
use std::{
    collections::VecDeque,
    future::{Future, ready},
};

#[path = "reconnect.rs"]
mod recovery;

struct Script<'a> {
    case: Case,
    trace: &'a mut Trace,
    queue: VecDeque<Frame>,
    binding: Attachment,
    execution: ExecutionId,
    connection: ConnectionId,
}

fn control(message: Control) -> Frame {
    Envelope::new(FrameId::generate(), 1, (), message).into()
}

fn reply(request: FrameId, message: Response) -> Frame {
    Envelope::new(FrameId::generate(), 1, Correlation { request }, message).into()
}

impl Script<'_> {
    fn event(&mut self, n: u64, value: Event) {
        let position = StreamPosition {
            stream: self.binding.stream.clone(),
            sequence: Sequence::new(n).unwrap(),
        };
        let meta = EventPosition {
            session: self.binding.session.clone(),
            position,
            request: None,
        };
        self.queue
            .push_back(Envelope::new(FrameId::generate(), 1, meta, value).into());
    }

    fn observations(&mut self, execution: ExecutionId, history: bool) {
        let message = MessageId::generate();
        let part = match (history, &self.case) {
            (true, _) => ContentPart::Text("history".into()),
            (_, Case::NonText) => ContentPart::Structured(serde_json::Value::Null),
            _ => ContentPart::Text("Café".into()),
        };
        let [open, add, close, end] = if !history && self.case == Case::History {
            [5, 6, 7, 8]
        } else {
            [1, 2, 3, 4]
        };
        let observe = |value| {
            Event::Message(Observed {
                execution: execution.clone(),
                value,
            })
        };
        if self.case != Case::Gap {
            self.event(open, observe(MessageEvent::Opened(message.clone())));
        }
        self.event(
            add,
            observe(MessageEvent::PartAdded(PartAdded {
                message: message.clone(),
                index: 0,
                part,
            })),
        );
        let (close, end) = if matches!(self.case, Case::OpenText | Case::OpenOther) {
            // Simulate updates caught between attachment and submission.
            let delta = PartDelta {
                message: message.clone(),
                index: 0,
                offset: 7,
                text: "!".into(),
            };
            self.event(3, observe(MessageEvent::PartDelta(delta)));
            if self.case == Case::OpenOther {
                let data = PartAdded {
                    message: message.clone(),
                    index: 1,
                    part: ContentPart::Structured(serde_json::Value::Null),
                };
                self.event(4, observe(MessageEvent::PartAdded(data)));
                (5, 6)
            } else {
                (4, 5)
            }
        } else {
            (close, end)
        };
        let seq = if self.case == Case::Incomplete {
            close
        } else {
            self.event(close, observe(MessageEvent::Closed(message)));
            end
        };
        let outcome = match self.case {
            Case::Cancelled => ExecutionOutcome::Cancelled,
            Case::Failed => ExecutionOutcome::Failed {
                code: ErrorCode::Standard(StandardErrorCode::BackendFailure),
                message: "fixture".into(),
                retryable: true,
            },
            _ => ExecutionOutcome::Completed { stop_reason: None },
        };
        self.event(
            seq,
            Event::Execution(ExecutionObservationPayload {
                execution_id: execution,
                observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                    outcome,
                }),
            }),
        );
    }

    fn submit(&mut self, id: FrameId, input: SubmitRequest) {
        assert_eq!(input.attachment, self.binding.attachment);
        self.trace.inputs.push(input.message);
        if let Case::Reject { ref code, observed } = self.case {
            let code = code.clone();
            if observed {
                self.observations(self.execution.clone(), false);
            }
            self.queue.push_back(reply(
                id,
                Response::Rejected(ProtocolError::new(ErrorCode::Standard(code), "refused")),
            ));
            return;
        }
        let execution = self.execution.clone();
        let mut request = id;
        if self.case == Case::UnknownRequest {
            request = FrameId::generate();
        }
        let mut observed = execution.clone();
        if self.case == Case::Mismatch {
            observed = ExecutionId::generate();
        }
        let receipt = reply(request, Response::Accepted(ExecutionAccepted { execution }));
        if !matches!(self.case, Case::OpenText | Case::OpenOther) {
            self.observations(observed, false);
        }
        match self.case {
            Case::Lost => {}
            Case::Late | Case::Mismatch => self.queue.push_back(receipt),
            _ => self.queue.push_front(receipt),
        }
    }
}

type Io<T> = std::result::Result<T, NetworkError>;

// Every read completes in one poll, so cancelling a pending read cannot lose data.
impl CancelSafeRead for Script<'_> {}

impl Carrier for Script<'_> {
    type Error = NetworkError;
    fn send(&mut self, frame: Frame) -> impl Future<Output = Io<()>> {
        match frame {
            Frame::Request(frame) if matches!(self.case, Case::Cut(_)) => self.exchange(frame),
            Frame::Request(frame) => match frame.message {
                Request::Attach(a) => {
                    assert_eq!(
                        a.target,
                        SessionTarget::Existing(self.binding.session.clone())
                    );
                    assert_eq!(a.access, AttachAccess::AcquireController);
                    assert!(a.after.is_none());
                    self.queue.push_back(reply(
                        frame.header.id,
                        Response::Attached(self.binding.clone()),
                    ));
                    if self.binding.high_water.is_some() {
                        let previous = match self.case {
                            Case::OpenText | Case::OpenOther => self.execution.clone(),
                            _ => ExecutionId::generate(),
                        };
                        self.observations(previous, true);
                    }
                }
                Request::Submit(input) => self.submit(frame.header.id, input),
                _ => panic!("unexpected request"),
            },
            Frame::Control(frame) => match frame.message {
                Control::Negotiate(offer) => {
                    self.trace.client = Some(offer.client);
                    self.queue.push_back(control(Control::Welcome(Welcome {
                        connection: self.connection.clone(),
                        capabilities: CapabilitySet::default(),
                    })));
                }
                Control::Ack(ack) => {
                    assert_eq!(ack.attachment, self.binding.attachment);
                    assert!(self.trace.accepted || self.trace.inputs.is_empty());
                    self.trace.acks.push(ack.position.sequence.get());
                    if (self.case == Case::FinalAckFails && ack.position.sequence.get() == 4)
                        || (self.case == Case::Cut(Cut::Ack) && ack.position.sequence.get() == 2)
                    {
                        self.trace.ack_failed = true;
                        return ready(Err(NetworkError::Network));
                    }
                }
                _ => panic!("unexpected control"),
            },
            _ => panic!("unexpected frame"),
        }
        ready(Ok(()))
    }

    fn recv(&mut self) -> impl Future<Output = Io<Option<Frame>>> {
        let frame = self.queue.pop_front();
        if matches!(&frame, Some(Frame::Response(r)) if matches!(r.message, Response::Accepted(_)))
        {
            self.trace.accepted = true;
        }
        if frame.is_none()
            && let Case::Cut(cut) = self.case
        {
            return ready(recovery::end(cut));
        }
        ready(Ok(frame))
    }

    fn shutdown(&mut self) -> impl Future<Output = Io<()>> {
        self.trace.closed = true;
        ready(
            if matches!(self.case, Case::Cut(cut) if cut != Cut::Shutdown) {
                Ok(())
            } else {
                Err(NetworkError::Network)
            },
        )
    }
}

pub(super) async fn scenario(case: Case, input: &str) -> (Result<Observed<Message>>, Trace) {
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
    let script = Script {
        case,
        trace: &mut trace,
        execution: ExecutionId::generate(),
        connection: ConnectionId::generate(),
        queue: VecDeque::from([hello]),
        binding,
    };
    let result = run(ready(Some(script)), ready(None), &session, input).await;
    (result, trace)
}

fn hello() -> Frame {
    control(Control::Hello(Hello {
        server_version: "fixture".into(),
        capabilities: vec![],
        limits: HelloLimits {
            max_frame_bytes: 65_536,
            replay_buffer_events: 16,
        },
    }))
}
