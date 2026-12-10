//! Explicit prompt activation. Configuration reload alone never mutates a live
//! conversation or silently changes the prefix of its next inference.
use super::{Service, ServiceError};
use norte_code_core::session_stats::PromptRevision;
use norte_code_wire::SessionKey;

impl Service {
    /// Apply the currently declared system prompt to *future* inferences in this
    /// session. Trusted host operation; do not call on behalf of an observer.
    ///
    /// The caller supplies the configuration revision they reviewed. The receipt
    /// contains no prompt text. Repeating the same content is idempotent.
    /// # Errors
    /// Busy sessions, stale revisions, storage failures or an undeclared prompt
    /// are refused; no historical message is rewritten.
    pub async fn apply_session_prompt(
        &self,
        key: &SessionKey,
        reviewed_revision: u64,
    ) -> Result<PromptRevision, ServiceError> {
        let _admission = self.turns.try_admit(key)?;
        self.recover_pending_terminal(key).await?;
        let active = self.configuration.active();
        if active.revision() != reviewed_revision {
            return Err(ServiceError::History(
                "configuration changed since review".into(),
            ));
        }
        let profile = self.profile_for_session_in(key, &active)?;
        let prompt = profile
            .system_prompt
            .ok_or(ServiceError::Unsupported("no system prompt declared"))?;
        if prompt.len() > 128 * 1024 {
            return Err(ServiceError::Unsupported("declared prompt exceeds 128 KiB"));
        }
        let id = norte::BlobId::of(prompt.as_bytes());
        let _writer = self.sessions.writer(key).await?;
        let mut stored = self
            .sessions
            .read(key, |r| {
                Self::stored_session(r, key, self.workspace_root.display().to_string())
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        let graph = self.store.load(stored.norte).await?;
        if graph.phase != crate::runtime::Phase::Idle {
            return Err(ServiceError::SessionBusy);
        }
        let stats = stored
            .stats
            .as_mut()
            .ok_or_else(|| ServiceError::History("missing session bookkeeping".into()))?;
        if self.configuration_revision() != reviewed_revision {
            return Err(ServiceError::History(
                "configuration changed since review".into(),
            ));
        }
        if let Some(existing) = stats.prompt_revisions.last().filter(|r| r.content == id) {
            return Ok(*existing);
        }
        if stats.prompt_revisions.len() >= 1024 {
            return Err(ServiceError::Unsupported("prompt revision history is full"));
        }
        let receipt = PromptRevision {
            sequence: u32::try_from(stats.prompt_revisions.len().saturating_add(1))
                .map_err(|_| ServiceError::Unsupported("prompt revision history is full"))?,
            config_revision: reviewed_revision,
            after_turn: stats.last_turn,
            content: self.blobs.put(prompt.as_bytes()).await?,
        };
        // Blob preparation is reversible and may await a slow store. Recheck the
        // reviewed revision at admission of the durable directory write. Once
        // admitted, the write is allowed to finish even if a later reload wins.
        if self.configuration_revision() != reviewed_revision {
            return Err(ServiceError::History(
                "configuration changed since review".into(),
            ));
        }
        stats.prompt_revisions.push(receipt);
        self.directory.save_session(&stored).await?;
        self.sessions
            .require_mut(key, |r| r.durable.prompt_revisions.push(receipt))?;
        Ok(receipt)
    }

    pub(super) fn bound_prompt(&self, key: &SessionKey) -> Option<norte::BlobId> {
        self.sessions
            .read(key, |r| {
                r.durable.prompt_revisions.last().map(|r| r.content)
            })
            .flatten()
    }
}
