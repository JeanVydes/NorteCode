//! One owner of a session's event sequence, and the delivery of its frames.
//!
//! Every frame of a session is numbered and written by the same task, so the
//! order a client reads is the order the journal holds. The alternative - a
//! lock held around the write - made every emitter wait for a disk while it
//! held an async mutex. Here the emitter only hands its frame to a bounded
//! queue and awaits the receipt.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use tokio::sync::Mutex as AsyncMutex;

use raep_types::Envelope;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot};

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
}

impl Writers {
    /// The writer of `session`, starting one if none is alive.
    ///
    /// This is the one place a writer is created: a second one for the same
    /// session would be a second owner of its sequence.
    #[cfg(test)]
    pub(super) fn writer_for_tests(
        &self,
        session: &str,
        start: impl FnOnce(mpsc::Receiver<Emission>),
    ) -> Arc<SessionWriter> {
        self.writer(session, start)
    }

    fn writer(
        &self,
        session: &str,
        start: impl FnOnce(mpsc::Receiver<Emission>),
    ) -> Arc<SessionWriter> {
        let mut writers = self
            .by_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        writers.retain(|_, writer| writer.strong_count() > 0);
        if let Some(writer) = writers.get(session).and_then(Weak::upgrade) {
            return writer;
        }
        let (queue, receiver) = mpsc::channel(EMISSION_QUEUE);
        let writer = Arc::new(SessionWriter { queue });
        writers.insert(session.to_owned(), Arc::downgrade(&writer));
        start(receiver);
        writer
    }
}

/// One emitter's handle on a session's writer.
pub(super) struct Writer {
    inner: Arc<SessionWriter>,
}

impl Writer {
    /// The writer of `session`, starting one with `start` if needed.
    pub(super) fn of(
        writers: &Writers,
        session: &str,
        start: impl FnOnce(mpsc::Receiver<Emission>),
    ) -> Self {
        Self {
            inner: writers.writer(session, start),
        }
    }

    /// Hands one frame to the writer and waits for what it published.
    ///
    /// # Errors
    ///
    /// Returns the writer's own error, or that the writer is gone - which is
    /// a frame that was not written and must not be reported as one.
    pub(super) async fn emit(&self, frame: Envelope<Value>) -> Result<Envelope<Value>, String> {
        let (done, answer) = oneshot::channel();
        self.inner
            .queue
            .send(Emission {
                _writer: Arc::clone(&self.inner),
                frame,
                done,
            })
            .await
            .map_err(|_| "the session's event writer is gone".to_owned())?;
        answer
            .await
            .map_err(|_| "the session's event writer dropped the frame".to_owned())?
    }
}

/// Runs one session's writer until no emitter holds it any more.
///
/// It owns exactly what a write needs - the sequence state, the journal and the
/// broadcast - and nothing else of the host.
pub(super) fn start_writer(
    session_id: String,
    mut queue: mpsc::Receiver<Emission>,
    state: Arc<AsyncMutex<ProtocolJournal>>,
    replay: Arc<dyn norte_code_core::replay::ReplayJournal>,
    events: broadcast::Sender<Envelope<Value>>,
) {
    tokio::spawn(async move {
        while let Some(emission) = queue.recv().await {
            let answer = write_frame(&session_id, emission.frame, &state, &replay, &events).await;
            // A client that stopped waiting does not stop the write: the frame
            // is already ordered and the journal must hold it.
            let _ = emission.done.send(answer);
        }
    });
}

/// Numbers, writes and publishes one frame.
async fn write_frame(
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
