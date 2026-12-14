//! Access to the replay journal.

use norte_code_core::replay::{ReplayError, ReplayWindow};

use super::{HostError, NorteCodeRaepHost};

/// Maps a journal failure onto the host's error.
fn failure(error: &ReplayError) -> HostError {
    HostError::Replay(error.to_string())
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
        let mut window = self
            .replay
            .after(session_id, sequence)
            .await
            .map_err(|error| failure(&error))?;
        window.meta.truncated |= self
            .state
            .lock()
            .await
            .publication_gaps
            .contains(session_id);
        for frame in &mut window.frames {
            super::public_projection::legacy(&mut frame.envelope)?;
        }
        Ok(window)
    }

    pub(crate) async fn replay_total(&self) -> Result<(u64, u64), HostError> {
        self.replay.total().await.map_err(|error| failure(&error))
    }

    pub(crate) async fn remove_replay(&self, session_id: &str) -> Result<(), HostError> {
        self.replay
            .remove(session_id)
            .await
            .map_err(|error| failure(&error))?;
        let mut state = self.state.lock().await;
        state.sequences.remove(session_id);
        state.publication_gaps.remove(session_id);
        Ok(())
    }
}
