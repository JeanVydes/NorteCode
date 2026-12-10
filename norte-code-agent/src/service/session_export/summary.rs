//! Read and activate the portable session summary.
use super::{Service, ServiceError, SessionKey};
impl Service {
    /// Returns the usage counters in the portable RAEP usage shape.
    #[must_use]
    pub fn session_usage_total(
        &self,
        key: &SessionKey,
    ) -> Option<norte_code_wire::usage::UsageTotal> {
        self.sessions.inspect(|sessions| {
            let record = sessions.get(key)?;
            Some(norte_code_wire::usage::UsageTotal {
                input_tokens: Some(record.durable.accounting.input_tokens),
                output_tokens: Some(record.durable.accounting.output_tokens),
                cached_tokens: Some(
                    record
                        .durable
                        .accounting
                        .cache_read_tokens
                        .saturating_add(record.durable.accounting.cache_write_tokens),
                ),
                reasoning_tokens: None,
                tool_calls: None,
                duration_ms: None,
                cost: Some(norte_code_wire::usage::UsageCost {
                    amount: record.durable.accounting.cost.max(0.0),
                    currency: "USD".to_owned(),
                }),
                extra: norte_code_wire::usage::UsageExtra {
                    requests: Some(record.durable.accounting.requests),
                    unpriced_requests: Some(record.durable.accounting.unpriced),
                },
            })
        })
    }

    /// Returns importer provenance stored with a portable session.
    #[must_use]
    pub fn session_imported_from(&self, key: &SessionKey) -> Option<norte_code_wire::ImportedFrom> {
        self.sessions
            .read(key, |record| record.durable.imported_from.clone())
            .flatten()
    }

    /// Whether a portable session is waiting for its first controller attach.
    #[must_use]
    pub fn session_imported_suspended(&self, key: &SessionKey) -> bool {
        self.sessions
            .read(key, |record| record.durable.imported_suspended)
            .unwrap_or(false)
    }

    /// Activates an imported session when its first controller attaches.
    ///
    /// # Errors
    ///
    /// Returns an error when the session is unknown or the directory write fails.
    pub async fn activate_imported_session(&self, key: &SessionKey) -> Result<bool, ServiceError> {
        let was_suspended = {
            self.sessions.require_mut(key, |record| {
                let was_suspended = record.durable.imported_suspended;
                record.durable.imported_suspended = false;
                was_suspended
            })?
        };
        if was_suspended {
            self.persist(key).await?;
        }
        Ok(was_suspended)
    }
}
