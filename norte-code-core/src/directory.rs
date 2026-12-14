//! The durable-state ports the service and its host depend on.
//!
//! A port is a trait; a backend is an adapter beside it. The types here are the
//! domain shapes a port speaks, so an adapter never has to redefine them.

mod creation;
use crate::session_stats::StoredStats;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
pub use creation::{
    CreateSessionError, SessionCreation, SessionCreationResult, SessionCreationStore,
};
use norte::{CallId, Result, SessionId};
use norte_code_wire::{Phase, SessionTitleSource};
use serde::{Deserialize, Serialize};

use crate::costs::CostRecord;
use crate::request_record::RequestRecord;

/// One logical session as Norte Code's own tables hold it.
///
/// The Norte session id is where the conversation lives; the rest is host
/// bookkeeping a client needs to list and resume work.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredSession {
    /// The stable client-facing key.
    pub key: String,
    /// The Norte session it maps to.
    pub norte: SessionId,
    /// The user-visible title, when one was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Who named the session.
    #[serde(default)]
    pub title_source: SessionTitleSource,
    /// The provider that served the session.
    ///
    /// It has a column of its own: a provider and a model are two facts, and a
    /// row that carried both in one string had to be split again to be read.
    #[serde(default)]
    pub provider: String,
    /// The model id the session last used.
    pub model: String,
    /// When the session was created.
    pub created_at: DateTime<Utc>,
    /// The last phase Norte Code observed, as its protocol names it.
    pub phase: Phase,
    /// Durable counters and resume settings. Missing or null means this row
    /// predates bookkeeping; an object records cumulative totals, including zero.
    /// Malformed values fail decoding rather than resetting a session.
    #[serde(default)]
    pub stats: Option<StoredStats>,
    /// Tools this session refuses without asking again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub denied_tools: Vec<String>,
    /// Tools this session allows without asking again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    /// The Norte session this one was compacted from, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacted_from: Option<SessionId>,
    /// The directory the session was working in, when the host recorded one.
    ///
    /// A session is about a tree: a path it read, a file it wrote, the project
    /// instructions it was given. Resuming one from another directory was
    /// resuming it somewhere the work does not apply: the tools re-root at the
    /// process's own directory, so a resumed session silently read the wrong
    /// files. The host stores where it was and goes back there.
    ///
    /// It is optional and it is in the blob rather than in a column: a session
    /// stored before this field existed has no directory, and a schema a reader
    /// has to migrate is a schema every reader has to keep a copy of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
}

/// A tool call that started but never recorded finishing.
///
/// At startup these are the calls a crash may have interrupted. A journaled
/// tool is not run again with the same call id, because its effect may already
/// have happened while Norte only guarantees commit-at-most-once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEffect {
    /// The session the call belongs to.
    pub session: SessionId,
    /// The call that started.
    pub call_id: CallId,
    /// The tool that started.
    pub tool: String,
}

/// Norte Code's own persistence, beside Norte's [`crate::Store`].
///
/// The agent keeps an in-memory map for speed and mirrors every change here so
/// a restart can rebuild it.
#[async_trait]
pub trait SessionDirectory: Send + Sync {
    /// Every stored session, newest first.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn sessions(&self) -> Result<Vec<StoredSession>>;
    /// Inserts or replaces one session.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn save_session(&self, session: &StoredSession) -> Result<()>;
    /// Removes one session and everything the backend holds for it.
    ///
    /// The key, the Norte session it names, its node tree, and the cost,
    /// telemetry, and effect rows written under either the key or the session
    /// id. Missing keys are not an error. It is one transaction, because a
    /// delete that removes the key and leaves the rows behind is a backend that
    /// grows a little with every session forgotten.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn delete_session(&self, key: &str) -> Result<()>;
    /// Removes all session data, telemetry, artifacts and pending interactions.
    /// Configuration stored in the settings table is preserved.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn clear_data(&self) -> Result<()>;
    /// Marks stored phases that cannot survive a process as idle.
    ///
    /// `streaming` describes a live turn; a hard kill leaves it behind, and no
    /// process is streaming that session after a restart. Returns how many rows
    /// changed.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn repair_interrupted(&self) -> Result<usize>;
}

/// Provider telemetry and accounting, ordered by the time of the request.
#[async_trait]
pub trait RequestLedger: Send + Sync {
    /// Records one model request in the cost ledger.
    ///
    /// The key is `(session, index)`, so recording the same request twice
    /// replaces its row rather than duplicating the spend.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn record_cost(&self, record: &CostRecord) -> Result<()>;
    /// Every ledger row, optionally only one session's, oldest first.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn costs(&self, session: Option<&str>) -> Result<Vec<CostRecord>>;
    /// Records one provider request for local telemetry.
    ///
    /// The id is the key, so replaying the same request replaces its row.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn record_request(&self, record: &RequestRecord) -> Result<()>;
    /// Every telemetry request, optionally only one session's, oldest first.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn requests(&self, session: Option<&str>) -> Result<Vec<RequestRecord>>;

    /// Every telemetry request started at or after `since`, oldest first.
    ///
    /// The time filter runs in the store, so a window never loads the whole
    /// history just to discard most of it.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn requests_since(&self, since: Option<&str>) -> Result<Vec<RequestRecord>>;

    /// The telemetry requests a query selects, in its own order and page.
    ///
    /// Every column can be filtered, ordered and paged. A backend that cannot
    /// push the query down filters in memory instead; the result is the same.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure, or names a column the query invented.
    async fn requests_query(
        &self,
        query: &norte_code_wire::request_query::RequestQuery,
    ) -> Result<Vec<RequestRecord>>;
}

/// Durable intents and outcomes for journaled tools.
#[async_trait]
pub trait EffectLog: Send + Sync {
    /// Records that a journaled tool is about to run.
    ///
    /// The engine calls it from the tool-metadata callback, immediately before
    /// the executor.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn effect_started(
        &self,
        session: SessionId,
        call_id: CallId,
        tool: &str,
        epoch: &str,
    ) -> Result<()>;
    /// Records that a journaled tool returned. A row that was never started is
    /// left alone (a denied call never reaches the metadata callback).
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn effect_finished(
        &self,
        session: SessionId,
        call_id: CallId,
        is_error: bool,
    ) -> Result<()>;
    /// Every call that started and has no recorded finish, from any process.
    ///
    /// # Errors
    ///
    /// Propagates a backend failure.
    async fn unfinished_effects(&self) -> Result<Vec<PendingEffect>>;
}

/// The directory-side capabilities supplied together by storage composition.
/// Domain consumers depend on the individual supertraits.
pub trait DirectoryBackend: SessionDirectory + RequestLedger + EffectLog {}
impl<T: SessionDirectory + RequestLedger + EffectLog> DirectoryBackend for T {}

#[cfg(test)]
mod tests {
    use super::StoredSession;
    use serde_json::json;

    #[test]
    fn missing_stats_are_distinct_from_zero_and_corruption_is_an_error() {
        let row = json!({
            "key": "legacy", "norte": norte::SessionId::new(), "model": "local",
            "created_at": "2020-01-01T00:00:00Z", "phase": "idle"
        });
        let load = |stats: Option<serde_json::Value>| {
            let mut row = row.clone();
            if let Some(stats) = stats {
                row["stats"] = stats;
            }
            serde_json::from_value::<StoredSession>(row)
        };
        assert!(load(None).unwrap().stats.is_none());
        assert!(load(Some(json!(null))).unwrap().stats.is_none());
        let zero = load(Some(json!({"requests":0}))).unwrap().stats.unwrap();
        assert_eq!(zero.requests, 0);
        for invalid in [
            json!(false),
            json!([]),
            json!({"requests":"0"}),
            json!({"schema_version":"99"}),
        ] {
            assert!(load(Some(invalid)).is_err());
        }
    }
}
