//! Public projection of material retained by a rewind.
use super::{MessageRole, ReplayedKind, Service, ServiceError, SessionKey};
impl Service {
    /// Reads the text history removed from the active model context by rewind.
    ///
    /// # Errors
    ///
    /// Returns an error when the session is unknown.
    #[allow(clippy::type_complexity)]
    pub fn session_rewound_history_with_turns(
        &self,
        key: &SessionKey,
    ) -> Result<
        Vec<(
            Option<u64>,
            MessageRole,
            ReplayedKind,
            String,
            i64,
            Option<String>,
        )>,
        ServiceError,
    > {
        self.require_record(key)?;
        Ok(self
            .sessions
            .read(key, |record| {
                record
                    .durable
                    .rewound_history
                    .iter()
                    .cloned()
                    .map(|item| {
                        let text = crate::service::turn::parts::archived_text(item.kind, item.text);
                        (
                            Some(item.turn),
                            item.role,
                            item.kind,
                            text,
                            item.timestamp,
                            item.call_id,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}
