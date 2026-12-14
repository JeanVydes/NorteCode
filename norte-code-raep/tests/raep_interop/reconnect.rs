//! End only the first HTTP event body, after a complete part but before Closed.
//! The protocol server, DELETE route and original execution all stay alive.
mod application;
use super::consumer::{self, Result};
use axum::{
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode},
    middleware::{Next, from_fn_with_state},
    response::Response,
};
use futures_util::StreamExt;
use norte_code_client::prompt::{Binding, existing_text_at};
use raep_transport::{SseCodec, SseRecord, WebSocketCodec};
use raep_types_v2::{
    AttachAccess, ContentPart, Control, Event, ExecutionId, ExecutionLifecycle,
    ExecutionObservation, ExecutionOutcome, Frame, MessageEvent, MessageId, Request as Command,
    Response as Reply, SessionId, SessionTarget, StreamPosition,
};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicUsize, Ordering},
};

const TRACE_LIMIT: usize = 24;
const LIMIT: usize = 64 * 1024;

#[derive(Debug)]
enum Mark {
    InvalidRecord,
    UnexpectedRoute,
    Negotiated,
    Attach(AttachAccess, SessionTarget, Option<StreamPosition>),
    Submit,
    Accepted(ExecutionId),
    Reader,
    Part(StreamPosition, ExecutionId, MessageId),
    Confirmed,
    Released,
    Closed(StreamPosition, ExecutionId, MessageId),
    Completed(StreamPosition, ExecutionId),
}

type Trace = Arc<Mutex<Vec<Mark>>>;

#[derive(Clone, Default)]
pub(super) struct Tap {
    trace: Trace,
    requests: Arc<AtomicUsize>,
    acks: application::Acks,
    #[cfg(unix)]
    release: Arc<tokio::sync::Notify>,
}

impl Tap {
    pub(super) fn install(&self, app: axum::Router) -> axum::Router {
        app.layer(from_fn_with_state(self.clone(), intercept))
    }

    pub(super) fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    pub(super) fn observed(&self, session: &SessionId) -> Result<(ExecutionId, MessageId)> {
        let log = self.trace.lock().unwrap_or_else(PoisonError::into_inner);
        verify(&log, session)
    }
}

fn record(trace: &Trace, mark: Mark) {
    let mut log = trace.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(log.len() < TRACE_LIMIT);
    log.push(mark);
}

#[tokio::test]
async fn shared_prompt_resumes_http_after_confirmed_part_without_resubmitting() -> Result<()> {
    let tap = Tap::default();
    super::run(
        consumer::Binding::HttpSse,
        async |endpoint, _, session| {
            let reply =
                existing_text_at(endpoint, Binding::HttpSse, session, consumer::PROMPT).await?;
            assert_eq!(
                reply.value.content.as_slice(),
                &[ContentPart::Text(consumer::REPLY.into())]
            );
            let (execution, message) = tap.observed(session)?;
            assert_eq!(execution, reply.execution);
            assert_eq!(message, reply.value.id);
            Ok(reply.value.id)
        },
        |app| tap.install(app),
    )
    .await
}

fn verify(log: &[Mark], session: &SessionId) -> Result<(ExecutionId, MessageId)> {
    use Mark::{
        Accepted, Attach, Closed, Completed, Confirmed, Negotiated, Part, Reader, Released, Submit,
    };
    let [
        Negotiated,
        Attach(AttachAccess::AcquireController, SessionTarget::Existing(first), None),
        Submit,
        Accepted(receipt),
        Reader,
        Part(prefix, original, part),
        Confirmed,
        Released,
        Negotiated,
        Attach(AttachAccess::Observe, SessionTarget::Existing(second), Some(after)),
        Reader,
        Closed(closed, resumed, end),
        Completed(terminal, settled),
        Released,
    ] = log
    else {
        return Err(format!("unexpected HTTP recovery sequence: {log:?}").into());
    };
    assert_eq!(first, session);
    assert_eq!(second, session);
    assert_eq!(prefix, after);
    for id in [original, resumed, settled] {
        assert_eq!(id, receipt);
    }
    assert_eq!(part, end);
    for (before, next) in [(prefix, closed), (closed, terminal)] {
        assert_eq!(before.stream, next.stream);
        assert_eq!(
            before.sequence.get().checked_add(1),
            Some(next.sequence.get())
        );
    }
    Ok((receipt.clone(), end.clone()))
}

async fn intercept(
    State(tap): State<Tap>,
    request: Request,
    next: Next,
) -> std::result::Result<Response, StatusCode> {
    tap.requests.fetch_add(1, Ordering::SeqCst);
    let path = request.uri().path();
    if request.method() == Method::POST && path == "/raep/v2/commands" {
        return command(tap, request, next).await;
    }
    let trace = tap.trace;
    let release = request.method() == Method::DELETE && path == "/raep/v2/connection";
    let events = request.method() == Method::GET
        && path.starts_with("/raep/v2/sessions/")
        && path.ends_with("/events");
    let hello = request.method() == Method::GET && path == "/raep/v2/info";
    if !hello && !release && !events {
        record(&trace, Mark::UnexpectedRoute);
    }
    let response = next.run(request).await;
    if release && response.status() == StatusCode::NO_CONTENT {
        record(&trace, Mark::Released);
        #[cfg(unix)]
        tap.release.notify_one();
    }
    if events && response.status() == StatusCode::OK {
        let first = !trace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|m| matches!(m, Mark::Reader));
        record(&trace, Mark::Reader);
        return Ok(response.map(|body| observe(body, trace, first)));
    }
    Ok(response)
}

// Restore the original bytes, including Accepted; never replay a command.
async fn command(
    tap: Tap,
    request: Request,
    next: Next,
) -> std::result::Result<Response, StatusCode> {
    let codec = WebSocketCodec::new(LIMIT);
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, LIMIT)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let frame = codec
        .decode_text(&bytes)
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let trace = tap.trace;
    let ack = tap.acks.observe(&frame);
    let submit = matches!(&frame, Frame::Request(r) if matches!(r.message, Command::Submit(_)));
    if submit {
        record(&trace, Mark::Submit);
    }
    let request = Request::from_parts(parts, Body::from(bytes));
    let response = next.run(request).await;
    if ack && response.status() != StatusCode::NO_CONTENT {
        record(&trace, Mark::InvalidRecord);
    }
    if submit {
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, LIMIT)
            .await
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        if let Frame::Response(answer) = codec
            .decode_text(&bytes)
            .map_err(|_| StatusCode::BAD_REQUEST)?
            && let Reply::Accepted(receipt) = answer.message
        {
            record(&trace, Mark::Accepted(receipt.execution));
        }
        return Ok(Response::from_parts(parts, Body::from(bytes)));
    }
    if response.status().is_success() {
        match frame {
            Frame::Control(control) => match control.message {
                Control::Negotiate(_) => record(&trace, Mark::Negotiated),
                Control::Ack(ack) => {
                    let mut log = trace.lock().unwrap_or_else(PoisonError::into_inner);
                    if matches!(log.last(), Some(Mark::Part(position, ..)) if position == &ack.position)
                    {
                        log.push(Mark::Confirmed);
                    }
                }
                _ => {}
            },
            Frame::Request(request) => {
                if let Command::Attach(binding) = request.message {
                    record(
                        &trace,
                        Mark::Attach(binding.access, binding.target, binding.after),
                    );
                }
            }
            _ => {}
        }
    }
    Ok(response)
}

fn observe(body: Body, trace: Trace, first: bool) -> Body {
    let codec = SseCodec::with_limit(LIMIT);
    let decoder = codec.decoder();
    // Axum's SSE body emits a data frame per record before network chunking.
    // Forward that frame intact; never poll the first subscription after PartAdded.
    let state = (body.into_data_stream(), codec, decoder, trace, false);
    Body::from_stream(futures_util::stream::unfold(
        state,
        move |(mut body, codec, mut decoder, trace, mut cut)| async move {
            if cut {
                return None;
            }
            let item = body.next().await?;
            if let Ok(bytes) = &item {
                let Ok(records) = decoder.feed(bytes) else {
                    record(&trace, Mark::InvalidRecord);
                    return None;
                };
                assert_eq!(records.len(), 1);
                if let [SseRecord::Event(event)] = records.as_slice() {
                    let Ok(envelope) = codec.decode(event) else {
                        record(&trace, Mark::InvalidRecord);
                        return None;
                    };
                    let position = envelope.header.metadata.position;
                    match envelope.message {
                        Event::Message(observed) => match observed.value {
                            MessageEvent::PartAdded(part) => {
                                record(
                                    &trace,
                                    Mark::Part(position, observed.execution, part.message),
                                );
                                cut = first;
                            }
                            MessageEvent::Closed(id) => {
                                record(&trace, Mark::Closed(position, observed.execution, id));
                            }
                            _ => {}
                        },
                        Event::Execution(event)
                            if matches!(
                                event.observation,
                                ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                                    outcome: ExecutionOutcome::Completed { .. }
                                })
                            ) =>
                        {
                            record(&trace, Mark::Completed(position, event.execution_id));
                        }
                        _ => {}
                    }
                }
            }
            Some((item, (body, codec, decoder, trace, cut)))
        },
    ))
}
