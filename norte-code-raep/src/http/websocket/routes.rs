//! Connection-local multiplexer: only a successful host attach can supply a receiver.
use std::{collections::VecDeque, sync::Arc};

use futures_util::future::select_all;
use raep_types::{Envelope, FrameId, FrameType, StandardFrameType};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;

use super::super::seen_frames::SeenFrames;
use crate::{NorteCodeRaepHost, host::live_delivery::ScopedLive, payloads::payload};

const MAX_ROUTES: usize = 16;
type Frame = Envelope<Value>;

struct Route {
    live: ScopedLive,
    id: FrameId,
    seen: SeenFrames<FrameId>,
}

pub(super) struct Routes {
    host: Arc<NorteCodeRaepHost>,
    entries: VecDeque<Route>,
}

impl Routes {
    pub(super) fn new(host: Arc<NorteCodeRaepHost>) -> Self {
        Self {
            host,
            entries: VecDeque::new(),
        }
    }

    pub(super) fn lease(&self, session: &str) -> Option<FrameId> {
        self.entries
            .iter()
            .find(|r| r.live.session() == session)
            .map(|r| r.id.clone())
    }

    pub(super) fn retry(&self, id: &FrameId) -> bool {
        self.entries
            .iter()
            .any(|r| &r.id == id && self.host.holds_stream(r.live.session(), id))
    }

    pub(super) fn has_room(&self, hint: &str) -> bool {
        self.entries.len() < MAX_ROUTES || self.entries.iter().any(|r| r.live.session() == hint)
    }

    pub(super) fn attach(&mut self, live: ScopedLive, id: FrameId, initial: &[Frame]) {
        self.remove(live.session());
        let seen = SeenFrames::from_initial(initial.iter().map(|f| f.id.clone()));
        self.entries.push_back(Route { live, id, seen });
    }

    pub(super) fn remove(&mut self, session: &str) {
        if let Some(i) = self
            .entries
            .iter()
            .position(|r| r.live.session() == session)
            && let Some(r) = self.entries.remove(i)
        {
            self.host.detach_stream(r.live.session(), &r.id);
        }
    }

    pub(super) fn remember_response(&mut self, frame: &Frame) {
        if let Some(r) = self
            .entries
            .iter_mut()
            .find(|r| r.live.session() == frame.session_id)
        {
            r.seen.insert(frame.id.clone());
        }
    }

    pub(super) async fn next(&mut self) -> Frame {
        loop {
            if self.entries.is_empty() {
                return std::future::pending().await;
            }
            // recv is cancellation-safe. Rotate the winner to the back so a hot session
            // cannot starve its neighbours. At most MAX_ROUTES futures, no pump tasks or queues.
            let (event, i, _) =
                select_all(self.entries.iter_mut().map(|r| Box::pin(r.live.recv()))).await;
            let Some(mut r) = self.entries.remove(i) else {
                continue;
            };
            let session = r.live.session();
            if !self.host.holds_stream(session, &r.id) {
                continue;
            }
            let frame = match event {
                Ok(f) if f.session_id == session && r.seen.insert(f.id.clone()) => Some(f),
                Ok(_) => None,
                Err(RecvError::Closed) => {
                    self.host.detach_stream(session, &r.id);
                    continue;
                }
                Err(RecvError::Lagged(lost)) => {
                    let mut f = Envelope::new(
                        FrameType::Standard(StandardFrameType::Error),
                        payload(raep_types::ErrorPayload {
                            code: "REPLAY_TRUNCATED".into(),
                            message: format!(
                                "this session dropped {lost} frames; resume from its last sequence number"
                            ),
                            retryable: Some(true),
                            details: None,
                        }),
                        crate::host::now_millis(),
                    );
                    session.clone_into(&mut f.session_id);
                    Some(f)
                }
            };
            self.entries.push_back(r);
            if let Some(f) = frame {
                return f;
            }
        }
    }
}

impl Drop for Routes {
    fn drop(&mut self) {
        for r in &self.entries {
            self.host.detach_stream(r.live.session(), &r.id);
        }
    }
}
