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

    fn tools(&mut self, execution: &ExecutionId) -> [u64; 4] {
        use raep_types_v2::{ToolCallId, ToolObservation, ToolResult, ToolSettlement};
        let first = ToolCallId::generate();
        let second = ToolCallId::generate();
        let event = |value| {
            Event::Tool(Observed {
                execution: execution.clone(),
                value,
            })
        };
        let settled = |id| {
            ToolObservation::Settled(ToolSettlement {
                id,
                result: ToolResult::Success(
                    Content::new(vec![ContentPart::Text("not the answer".into())]).unwrap(),
                ),
            })
        };
        if self.case == Case::ToolUnknown {
            self.event(1, event(settled(first)));
            return [2, 3, 4, 5];
        }
        if let Case::ToolPrefaces(count) = self.case {
            let preface = |value| {
                Event::Message(Observed {
                    execution: execution.clone(),
                    value,
                })
            };
            let mut seq = 1;
            for _ in 0..count {
                let id = MessageId::generate();
                let call = ToolCallId::generate();
                self.event(seq, preface(MessageEvent::Opened(id.clone())));
                self.event(
                    seq.saturating_add(1),
                    preface(MessageEvent::PartAdded(PartAdded {
                        message: id.clone(),
                        index: 0,
                        part: ContentPart::Text("preface".into()),
                    })),
                );
                self.event(seq.saturating_add(2), preface(MessageEvent::Closed(id)));
                self.event(
                    seq.saturating_add(3),
                    event(ToolObservation::Started(call.clone())),
                );
                self.event(seq.saturating_add(4), event(settled(call)));
                seq = seq.saturating_add(5);
            }
            return [
                seq,
                seq.saturating_add(1),
                seq.saturating_add(2),
                seq.saturating_add(3),
            ];
        }
        if self.case == Case::Tools {
            let id = MessageId::generate();
            let preface = |value| {
                Event::Message(Observed {
                    execution: execution.clone(),
                    value,
                })
            };
            self.event(1, preface(MessageEvent::Opened(id.clone())));
            self.event(
                2,
                preface(MessageEvent::PartAdded(PartAdded {
                    message: id.clone(),
                    index: 0,
                    part: ContentPart::Text("preface".into()),
                })),
            );
            self.event(3, preface(MessageEvent::Closed(id)));
            self.event(4, event(ToolObservation::Started(first.clone())));
            self.event(5, event(ToolObservation::Started(second.clone())));
            self.event(6, event(settled(second)));
            self.event(7, event(settled(first)));
            return [8, 9, 10, 11];
        }
        self.event(1, event(ToolObservation::Started(first.clone())));
        match self.case {
            Case::ToolDuplicate => self.event(2, event(ToolObservation::Started(first))),
            Case::ToolWrongExecution => self.event(
                2,
                Event::Tool(Observed {
                    execution: ExecutionId::generate(),
                    value: settled(first),
                }),
            ),
            _ => return [2, 3, 4, 5],
        }
        [3, 4, 5, 6]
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
        } else if !history
            && matches!(
                self.case,
                Case::Tools
                    | Case::ToolPrefaces(_)
                    | Case::ToolUnknown
                    | Case::ToolDuplicate
                    | Case::ToolWrongExecution
                    | Case::ToolCancelled
                    | Case::ToolUnsettled
            )
        {
            self.tools(&execution)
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
            Case::Cancelled | Case::CancelRequested | Case::ToolCancelled => {
                ExecutionOutcome::Cancelled
            }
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
                    let resume = a.after.is_some();
                    assert!(self.trace.attach.replace(a).is_none());
                    if matches!(self.case, Case::Expired | Case::UncorrelatedExpiry) {
                        let id = if self.case == Case::Expired {
                            frame.header.id
                        } else {
                            FrameId::generate()
                        };
                        let error = ProtocolError::replay_unavailable(
                            "private remote detail",
                            raep_types_v2::ReplayGap {
                                stream: self.binding.stream.clone(),
                                earliest: None,
                                high_water: Sequence::new(42),
                            },
                        );
                        self.queue.push_back(reply(id, Response::Rejected(error)));
                        return ready(Ok(()));
                    }
                    self.queue.push_back(reply(
                        frame.header.id,
                        Response::Attached(self.binding.clone()),
                    ));
                    if !resume && self.binding.high_water.is_some() {
                        let previous = match self.case {
                            Case::OpenText | Case::OpenOther => self.execution.clone(),
                            _ => ExecutionId::generate(),
                        };
                        self.observations(previous, true);
                    }
                }
                Request::Submit(input) => self.submit(frame.header.id, input),
                Request::Cancel(cancel) => {
                    assert!(self.trace.accepted);
                    assert_eq!(self.binding.mode, AttachMode::Controller);
                    assert_eq!(cancel.attachment, self.binding.attachment);
                    assert_eq!(cancel.execution, self.execution);
                    assert!(
                        self.trace
                            .cancel_invocation
                            .replace(cancel.invocation)
                            .is_none()
                    );
                    let ack = match self.case {
                        Case::CancelDenied => Response::Rejected(ProtocolError::new(
                            ErrorCode::Standard(StandardErrorCode::Unauthorized),
                            "lost lease",
                        )),
                        Case::CancelMismatch => {
                            Response::CancellationRequested(ExecutionId::generate())
                        }
                        _ => Response::CancellationRequested(cancel.execution),
                    };
                    self.queue.push_front(reply(frame.header.id, ack));
                }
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
                    self.trace
                        .steps
                        .lock()
                        .unwrap()
                        .push(Step::Ack(ack.position.sequence.get()));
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
            self.trace.steps.lock().unwrap().push(Step::Accepted);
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

#[path = "application.rs"]
mod application;

pub(super) async fn scenario(case: Case, input: &str) -> (Result<Observed<Message>>, Trace) {
    application::exercise(case, input, true).await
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
