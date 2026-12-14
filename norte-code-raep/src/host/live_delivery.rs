//! Live delivery only. The journal and the per-session writer retain sole ownership of cursors.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use raep_types::Envelope;
use serde_json::Value;
use tokio::sync::broadcast::{self, Receiver, Sender, error::RecvError};

use super::HostError;
use super::attachments::AttachmentLifetime;
use super::turn_admission::TurnAdmission;

type Frame = Envelope<Value>;
type Channels = Arc<Mutex<HashMap<String, (Sender<Frame>, usize)>>>;

#[derive(Clone)]
pub(super) struct LiveDelivery {
    all: Sender<Frame>,
    channels: Channels,
    capacity: usize,
}

impl LiveDelivery {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            all: broadcast::channel(capacity).0,
            channels: Channels::default(),
            capacity,
        }
    }

    pub(super) fn subscribe(&self) -> Receiver<Frame> {
        self.all.subscribe()
    }

    pub(super) fn scoped(&self, id: &str) -> ScopedLive {
        let mut channels = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        let (sender, subscribers) = channels
            .entry(id.to_owned())
            .or_insert_with(|| (broadcast::channel(self.capacity).0, 0));
        *subscribers = subscribers.saturating_add(1);
        ScopedLive {
            channels: self.channels.clone(),
            id: id.to_owned(),
            receiver: sender.subscribe(),
            replay_through: None,
        }
    }

    pub(super) fn send(&self, frame: Frame) {
        let sender = self
            .channels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&frame.session_id)
            .map(|(sender, _)| sender.clone());
        if let Some(sender) = sender {
            if self.all.receiver_count() > 0 {
                let _ = self.all.send(frame.clone());
            }
            let _ = sender.send(frame);
        } else {
            let _ = self.all.send(frame);
        }
    }
}

pub(crate) enum StreamBinding<'a> {
    Attach(&'a mut Option<ScopedLive>),
    Detach(&'a raep_types::FrameId),
}

pub(crate) struct ScopedLive {
    channels: Channels,
    id: String,
    receiver: Receiver<Frame>,
    replay_through: Option<u64>,
}

impl Drop for ScopedLive {
    fn drop(&mut self) {
        let mut channels = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, subscribers)) = channels.get_mut(&self.id) {
            *subscribers = subscribers.saturating_sub(1);
            if *subscribers == 0 {
                channels.remove(&self.id);
            }
        }
    }
}

impl ScopedLive {
    pub(super) fn record_replay(&mut self, replay: &[Frame]) {
        self.replay_through = replay.iter().filter_map(|frame| frame.seq).max();
    }

    /// Send unsequenced/private replies directly; the already-subscribed session writer
    /// supplies all newer numbered frames, including the attachment itself.
    pub(crate) fn retain_sse_prelude(&self, initial: &mut Vec<Frame>) {
        // Overrides emitted before the replay snapshot can also appear in its reply.
        // Only the original replay prefix goes out of band, never such a duplicate.
        let mut remaining = self.replay_through;
        initial.retain(|frame| match (frame.seq, remaining) {
            (None, _) => true,
            (Some(seq), Some(end)) if seq <= end => {
                if seq == end {
                    remaining = None;
                }
                true
            }
            _ => false,
        });
    }

    fn in_replay(&self, frame: &Frame) -> bool {
        frame
            .seq
            .zip(self.replay_through)
            .is_some_and(|(seq, end)| seq <= end)
    }

    pub(crate) async fn next_sse_frame(&mut self) -> Result<Frame, RecvError> {
        loop {
            let frame = self.recv().await?;
            if !self.in_replay(&frame) {
                return Ok(frame);
            }
        }
    }

    pub(crate) fn session(&self) -> &str {
        &self.id
    }

    pub(crate) async fn recv(&mut self) -> Result<Frame, RecvError> {
        self.receiver.recv().await
    }
}

impl super::NorteCodeRaepHost {
    /// Returns a receiver for live frames emitted by any attached connection.
    #[must_use]
    pub fn subscribe(&self) -> Receiver<Envelope<Value>> {
        self.events.subscribe()
    }

    pub(crate) async fn handle_stream_detach(
        &self,
        frame: Frame,
        principal: &str,
        lease: &raep_types::FrameId,
    ) -> Result<Vec<Frame>, HostError> {
        self.dispatch(
            frame,
            Some(principal),
            None,
            AttachmentLifetime::Stream,
            &mut TurnAdmission::default(),
            Some(StreamBinding::Detach(lease)),
        )
        .await
    }

    pub(crate) async fn handle_stream(
        &self,
        frame: Envelope<Value>,
        principal: &str,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.dispatch(
            frame,
            Some(principal),
            None,
            AttachmentLifetime::Stream,
            &mut TurnAdmission::default(),
            None,
        )
        .await
    }

    #[cfg(test)]
    pub(crate) fn live_session_count(&self) -> usize {
        self.events
            .channels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub(crate) fn holds_stream(&self, session: &str, id: &raep_types::FrameId) -> bool {
        self.leases
            .leases()
            .get(session)
            .is_some_and(|leases| leases.active.holds_stream(id))
    }

    /// A cached attach response alone does not return a fresh stream capability.
    pub(crate) async fn open_event_stream(
        &self,
        frame: Frame,
        principal: &str,
    ) -> Result<(Vec<Frame>, ScopedLive), HostError> {
        let mut live = None;
        let initial = self
            .dispatch(
                frame,
                Some(principal),
                None,
                AttachmentLifetime::Stream,
                &mut TurnAdmission::default(),
                Some(StreamBinding::Attach(&mut live)),
            )
            .await?;
        Ok((initial, live.ok_or(HostError::ResponseNotRetained)?))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/http/sse_attach_cutover.rs"]
mod sse_attach_cutover;
