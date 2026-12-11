//! One owner of a session's event sequence, and the delivery of its frames.
//!
//! Every frame of a session is numbered and written by the same task, so the
//! order a client reads is the order the journal holds. The alternative - a
//! lock held around the write - made every emitter wait for a disk while it
//! held an async mutex. Here the emitter only hands its frame to a bounded
//! queue and awaits the receipt.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use tokio::sync::Mutex as AsyncMutex;

use raep_types::Envelope;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use super::stores::ProtocolJournal;

/// How many frames may wait for one session's writer.
///
/// A bounded queue is backpressure: a client that emits faster than a disk
/// writes waits, instead of growing the host's memory without limit.
const EMISSION_QUEUE: usize = 256;

/// One frame to number, write and publish.
pub(super) struct Emission {
    // An accepted frame keeps this writer exclusive even if its waiting emitter is cancelled.
    _writer: Arc<SessionWriter>,
    pub(super) frame: Envelope<Value>,
    pub(super) done: oneshot::Sender<Result<Envelope<Value>, String>>,
}

/// The writer of one session's frames.
pub(super) struct SessionWriter {
    queue: mpsc::Sender<Emission>,
}

/// The writers of the sessions this host has emitted for.
#[derive(Default)]
pub(super) struct Writers {
    by_session: Mutex<HashMap<String, Weak<SessionWriter>>>,
    tasks: TaskTracker,
    closing: CancellationToken,
}

const CLOSED: &str = "event writer admission is closed";

impl Writers {
    // Hold the same lock as creation and permit commit at the admission cutoff.
    fn close(&self) {
        let _gate = self
            .by_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.tasks.close();
        self.closing.cancel();
    }

    pub(super) async fn shutdown(&self) {
        self.close();
        self.tasks.wait().await;
    }
}

/// One emitter's handle on a session's writer.
pub(super) struct Writer {
    inner: Arc<SessionWriter>,
    registry: Arc<Writers>,
}

impl Writer {
    /// Only one live writer can own the sequence for a given session.
    pub(super) fn of<F: Future<Output = ()> + Send + 'static>(
        registry: &Arc<Writers>,
        session: &str,
        start: impl FnOnce(mpsc::Receiver<Emission>, CancellationToken) -> F,
    ) -> Result<Self, String> {
        let mut writers = registry
            .by_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if registry.tasks.is_closed() {
            return Err(CLOSED.to_owned());
        }
        writers.retain(|_, writer| writer.strong_count() > 0);
        let inner = if let Some(writer) = writers.get(session).and_then(Weak::upgrade) {
            writer
        } else {
            let (queue, receiver) = mpsc::channel(EMISSION_QUEUE);
            let writer = Arc::new(SessionWriter { queue });
            writers.insert(session.to_owned(), Arc::downgrade(&writer));
            registry
                .tasks
                .spawn(start(receiver, registry.closing.clone()));
            writer
        };
        Ok(Self {
            inner,
            registry: Arc::clone(registry),
        })
    }

    /// Hands one frame to the writer and waits for what it published.
    ///
    /// # Errors
    ///
    /// Returns the writer's own error, or that the writer is gone - which is
    /// a frame that was not written and must not be reported as one.
    pub(super) async fn emit(&self, frame: Envelope<Value>) -> Result<Envelope<Value>, String> {
        let (done, answer) = oneshot::channel();
        let permit = tokio::select! {
            biased;
            () = self.registry.closing.cancelled() => return Err(CLOSED.to_owned()),
            result = self.inner.queue.reserve() =>
                result.map_err(|_| "the session's event writer is gone".to_owned())?,
        };
        {
            let _gate = self
                .registry
                .by_session
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if self.registry.tasks.is_closed() {
                return Err(CLOSED.to_owned());
            }
            permit.send(Emission {
                _writer: Arc::clone(&self.inner),
                frame,
                done,
            });
        }
        answer
            .await
            .map_err(|_| "the session's event writer dropped the frame".to_owned())?
    }
}

/// Runs one session's writer until no emitter holds it any more.
///
/// It owns exactly what a write needs - the sequence state, the journal and the
/// broadcast - and nothing else of the host.
pub(super) async fn start_writer(
    session_id: String,
    mut queue: mpsc::Receiver<Emission>,
    closing: CancellationToken,
    state: Arc<AsyncMutex<ProtocolJournal>>,
    replay: Arc<dyn norte_code_core::replay::ReplayJournal>,
    events: broadcast::Sender<Envelope<Value>>,
) {
    loop {
        let emission = tokio::select! {
            biased;
            () = closing.cancelled(), if !queue.is_closed() => {
                queue.close();
                continue;
            }
            item = queue.recv() => item,
        };
        if let Some(emission) = emission {
            let answer = write_frame(&session_id, emission.frame, &state, &replay, &events).await;
            // A client that stopped waiting does not stop the write: the frame
            // is already ordered and the journal must hold it.
            let _ = emission.done.send(answer);
        } else {
            break;
        }
    }
}

/// Numbers, writes and publishes one frame.
async fn write_frame(
    session_id: &str,
    frame: Envelope<Value>,
    state: &AsyncMutex<ProtocolJournal>,
    replay: &Arc<dyn norte_code_core::replay::ReplayJournal>,
    events: &broadcast::Sender<Envelope<Value>>,
) -> Result<Envelope<Value>, String> {
    if state.lock().await.publication_gaps.contains(session_id) {
        let barrier = recovery_control(session_id);
        append_frame(session_id, barrier, state, replay, events).await?;
        state.lock().await.publication_gaps.remove(session_id);
    }
    let result = append_frame(session_id, frame, state, replay, events).await;
    if result.is_err() {
        signal_gap(session_id, state, events).await;
    }
    result
}

/// A live recovery control has no seq, makes no claim that the lost frame was persisted,
/// and never advances a resume cursor. One per gap is enough even if the journal remains down.
pub(super) async fn signal_gap(
    session: &str,
    state: &AsyncMutex<ProtocolJournal>,
    events: &broadcast::Sender<Envelope<Value>>,
) {
    if state
        .lock()
        .await
        .publication_gaps
        .insert(session.to_owned())
    {
        let _ = events.send(recovery_control(session));
    }
}

fn recovery_control(session: &str) -> Envelope<Value> {
    let payload = raep_types::ErrorPayload {
        code: norte_code_wire::ErrorCode::ReplayUnavailable.to_string(),
        message:
            "A turn event could not be published. Refresh this session's history and active turn."
                .into(),
        retryable: Some(false),
        details: None,
    };
    let mut frame = Envelope::new(
        super::standard(raep_types::StandardFrameType::Error),
        crate::payloads::payload(payload),
        super::now_millis(),
    );
    frame.session_id = session.into();
    frame
}

async fn append_frame(
    session_id: &str,
    mut frame: Envelope<Value>,
    state: &AsyncMutex<ProtocolJournal>,
    replay: &Arc<dyn norte_code_core::replay::ReplayJournal>,
    events: &broadcast::Sender<Envelope<Value>>,
) -> Result<Envelope<Value>, String> {
    let current = if let Some(current) = state.lock().await.sequences.get(session_id).copied() {
        current
    } else {
        replay
            .last_seq(session_id)
            .await
            .map_err(|error| error.to_string())?
            .unwrap_or(0)
    };
    let next = current
        .checked_add(1)
        .ok_or_else(|| "session sequence exhausted".to_owned())?;
    frame.seq = Some(next);
    let recorded = norte_code_core::replay::ReplayFrame {
        session: session_id.to_owned(),
        envelope: frame.clone(),
    };
    replay
        .append(&recorded)
        .await
        .map_err(|error| error.to_string())?;
    {
        let mut state = state.lock().await;
        state.sequences.insert(session_id.to_owned(), next);
        if let Some(turn_id) = &frame.turn_id {
            let key = (session_id.to_owned(), turn_id.clone());
            if state.turn_request_fingerprints.contains_key(&key) {
                state.turn_request_frames.insert(key, frame.clone());
            }
        }
    }
    let _ = events.send(frame.clone());
    Ok(frame)
}

#[cfg(test)]
#[path = "../../tests/unit/host/emission.rs"]
mod tests;
