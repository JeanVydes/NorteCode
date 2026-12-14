//! Pinning the turns that stay verbatim through compaction.
//!
//! The list is persisted with the session's stats so a compaction sees the
//! same pins the client set, and so a restart keeps them. The RAEP host
//! forwards `CONTEXT_PIN` here so the pins it echoes and the pins the
//! compaction seeds keep agree.

use norte_code_wire::SessionKey;

use super::{Service, ServiceError};

/// How many turns may be pinned per session.
pub const MAX_PINNED_TURNS: usize = 20;

impl Service {
    /// Pins or unpins `turn_ids` for `key` and persists the result.
    ///
    /// The request is all-or-nothing: pinning turns that would grow the
    /// list past [`MAX_PINNED_TURNS`] pins none of them.
    ///
    /// Returns the pinned ids after the change, sorted the way a caller can
    /// show or forward them.
    ///
    /// # Errors
    ///
    /// Returns an error when the session is unknown, the pin list overflows,
    /// or the record cannot be persisted.
    pub async fn pin_turns(
        &self,
        key: &SessionKey,
        turn_ids: &[String],
        pinned: bool,
    ) -> Result<Vec<String>, ServiceError> {
        let writer = self.sessions.writer(key).await?;
        let mut stored = self
            .sessions
            .read(key, |r| {
                Self::stored_session(r, key, self.workspace_root.display().to_string())
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        let stats = stored
            .stats
            .as_mut()
            .ok_or_else(|| ServiceError::History("missing session bookkeeping".into()))?;
        let pins = &mut stats.pinned_turn_ids;
        let before = pins.len();
        for id in turn_ids {
            if pinned {
                pins.insert(id.clone());
                if pins.len() > MAX_PINNED_TURNS {
                    return Err(ServiceError::History(
                        "PAYLOAD_TOO_LARGE: too many pinned turns".into(),
                    ));
                }
            } else {
                pins.remove(id);
            }
        }
        if pins.len() == before {
            return Ok(self.pinned_turns(key));
        }
        // The session writer orders this change with checkpoint publication. Finish
        // an admitted save even if the requesting controller disconnects.
        let pins = pins.clone();
        let directory = self.directory.clone();
        let sessions = self.sessions.clone();
        let key = key.clone();
        tokio::spawn(async move {
            let _writer = writer;
            directory.save_session(&stored).await?;
            let mut reply = pins.iter().cloned().collect::<Vec<_>>();
            reply.sort();
            sessions.require_mut(&key, |r| {
                r.durable.pinned_turn_ids = pins;
                r.live.pin_epoch = uuid::Uuid::new_v4();
                r.live.projection_grant = None;
                r.live.invalidate_summary_route();
            })?;
            Ok(reply)
        })
        .await
        .map_err(|_| ServiceError::History("pin publication interrupted".into()))?
    }

    pub(super) fn pin_epoch(&self, key: &SessionKey) -> Option<uuid::Uuid> {
        self.sessions.read(key, |r| r.live.pin_epoch)
    }

    /// The pinned turns for `key`, sorted.
    #[must_use]
    pub fn pinned_turns(&self, key: &SessionKey) -> Vec<String> {
        self.sessions.inspect(|sessions| {
            sessions.get(key).map_or_else(Vec::new, |record| {
                let mut pins: Vec<String> =
                    record.durable.pinned_turn_ids.iter().cloned().collect();
                pins.sort();
                pins
            })
        })
    }
}
