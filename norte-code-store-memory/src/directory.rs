//! An in-memory [`SessionDirectory`], for tests and one-shot runs.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use norte::{CallId, Result, SessionId};
use norte_code_wire::Phase;

use norte_code_core::costs::CostRecord;
use norte_code_core::directory::{PendingEffect, SessionDirectory, StoredSession};
use norte_code_core::request_query_memory::{compare, keeps};
use norte_code_core::request_record::RequestRecord;

/// A directory that keeps everything in memory, for tests and one-shot runs.
#[derive(Debug, Default)]
pub struct InMemoryDirectory {
    sessions: Mutex<BTreeMap<String, StoredSession>>,
    effects: Mutex<BTreeMap<(SessionId, CallId), EffectEntry>>,
    costs: Mutex<BTreeMap<(String, u64), CostRecord>>,
    requests: Mutex<BTreeMap<String, RequestRecord>>,
}

#[derive(Debug)]
struct EffectEntry {
    tool: String,
    done: bool,
    #[allow(dead_code)]
    is_error: Option<bool>,
}

impl InMemoryDirectory {
    /// An empty directory.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl SessionDirectory for InMemoryDirectory {
    async fn sessions(&self) -> Result<Vec<StoredSession>> {
        let mut sessions: Vec<StoredSession> = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.created_at));
        Ok(sessions)
    }

    async fn save_session(&self, session: &StoredSession) -> Result<()> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session.key.clone(), session.clone());
        Ok(())
    }

    async fn delete_session(&self, key: &str) -> Result<()> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
        // The contract is that a session takes its telemetry and cost with it:
        // a backend that kept them would differ from the others in what a
        // restart shows.
        self.costs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(session, _), _| session != key);
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, record| record.session != key);
        Ok(())
    }

    async fn clear_data(&self) -> Result<()> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.effects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.costs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        Ok(())
    }

    async fn repair_interrupted(&self) -> Result<usize> {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let mut repaired: usize = 0;
        for session in sessions.values_mut() {
            if session.phase == Phase::Running {
                session.phase = Phase::Idle;
                repaired = repaired.saturating_add(1);
            }
        }
        Ok(repaired)
    }

    async fn record_cost(&self, record: &CostRecord) -> Result<()> {
        self.costs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((record.session.clone(), record.index), record.clone());
        Ok(())
    }

    async fn costs(&self, session: Option<&str>) -> Result<Vec<CostRecord>> {
        let costs = self.costs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records: Vec<CostRecord> = costs
            .values()
            .filter(|record| session.is_none_or(|key| record.session == key))
            .cloned()
            .collect();
        records.sort_by(|left, right| {
            (left.recorded_at, left.session.as_str(), left.index).cmp(&(
                right.recorded_at,
                right.session.as_str(),
                right.index,
            ))
        });
        Ok(records)
    }

    async fn record_request(&self, record: &RequestRecord) -> Result<()> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(record.id.clone(), record.clone());
        Ok(())
    }

    async fn requests(&self, session: Option<&str>) -> Result<Vec<RequestRecord>> {
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records: Vec<RequestRecord> = requests
            .values()
            .filter(|record| session.is_none_or(|key| record.session == key))
            .cloned()
            .collect();
        records.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(records)
    }

    async fn requests_query(
        &self,
        query: &norte_code_wire::request_query::RequestQuery,
    ) -> Result<Vec<RequestRecord>> {
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records: Vec<RequestRecord> = requests
            .values()
            .filter(|record| query.filters.iter().all(|filter| keeps(record, filter)))
            .cloned()
            .collect();
        records.sort_by(|left, right| {
            let mut order = std::cmp::Ordering::Equal;
            for rule in &query.order {
                order = order.then_with(|| compare(left, right, rule));
            }
            order.then_with(|| {
                (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
            })
        });
        let start = usize::try_from(query.offset.unwrap_or(0)).unwrap_or(usize::MAX);
        let records = records.into_iter().skip(start);
        Ok(match query.limit {
            Some(limit) => records
                .take(usize::try_from(limit).unwrap_or(usize::MAX))
                .collect(),
            None => records.collect(),
        })
    }

    async fn requests_since(&self, since: Option<&str>) -> Result<Vec<RequestRecord>> {
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records: Vec<RequestRecord> = requests
            .values()
            .filter(|record| {
                since.is_none_or(|since| record.started_at.to_rfc3339().as_str() >= since)
            })
            .cloned()
            .collect();
        records.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(records)
    }

    async fn effect_started(
        &self,
        session: SessionId,
        call_id: CallId,
        tool: &str,
        _epoch: &str,
    ) -> Result<()> {
        self.effects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                (session, call_id),
                EffectEntry {
                    tool: tool.to_owned(),
                    done: false,
                    is_error: None,
                },
            );
        Ok(())
    }

    async fn effect_finished(
        &self,
        session: SessionId,
        call_id: CallId,
        is_error: bool,
    ) -> Result<()> {
        if let Some(entry) = self
            .effects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&(session, call_id))
        {
            entry.done = true;
            entry.is_error = Some(is_error);
        }
        Ok(())
    }

    async fn unfinished_effects(&self) -> Result<Vec<PendingEffect>> {
        Ok(self
            .effects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, entry)| !entry.done)
            .map(|((session, call_id), entry)| PendingEffect {
                session: *session,
                call_id: *call_id,
                tool: entry.tool.clone(),
            })
            .collect())
    }
}
