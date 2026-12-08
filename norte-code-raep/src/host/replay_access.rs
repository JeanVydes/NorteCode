//! Access to the replay journal.

use norte_code_protocol::replay::{ReplayError, ReplayFrame, ReplayWindow};
use raep_types::Envelope;
use serde_json::Value;

use super::{HostError, NorteCodeRaepHost};

/// Maps a journal failure onto the host's error.
fn failure(error: &ReplayError) -> HostError {
    HostError::Replay(error.to_string())
}

/// The port's view of one envelope.
fn frame_of(envelope: &Envelope<Value>) -> ReplayFrame {
    ReplayFrame {
        session: envelope.session_id.clone(),
        envelope: envelope.clone(),
    }
}

impl NorteCodeRaepHost {
    pub(crate) async fn replay_last_seq(&self, session_id: &str) -> Result<Option<u64>, HostError> {
        self.replay
            .last_seq(session_id)
            .await
            .map_err(|error| failure(&error))
    }

    pub(crate) async fn replay_after(
        &self,
        session_id: &str,
        sequence: u64,
    ) -> Result<ReplayWindow, HostError> {
        self.replay
            .after(session_id, sequence)
            .await
            .map_err(|error| failure(&error))
    }

    pub(crate) async fn replay_total(&self) -> Result<(u64, u64), HostError> {
        self.replay.total().await.map_err(|error| failure(&error))
    }

    pub(crate) async fn remove_replay(&self, session_id: &str) -> Result<(), HostError> {
        self.replay
            .remove(session_id)
            .await
            .map_err(|error| failure(&error))
    }

    pub(crate) async fn append_replay(&self, frame: &Envelope<Value>) -> Result<(), HostError> {
        self.replay
            .append(&frame_of(frame))
            .await
            .map_err(|error| failure(&error))
    }
}
