//! An in-memory [`SessionDirectory`], for tests and one-shot runs.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use norte::{CallId, Result, SessionId};
use norte_code_wire::Phase;

use norte_code_core::costs::CostRecord;
use norte_code_core::directory::{
    EffectLog, PendingEffect, RequestLedger, SessionDirectory, StoredSession,
};
use norte_code_core::request_query_memory::{compare, keeps};
use norte_code_core::request_record::RequestRecord;

/// A directory that keeps everything in memory, for tests and one-shot runs.
#[derive(Debug, Default)]
pub struct InMemoryDirectory {
    state: Mutex<DirectoryState>,
}

/// Directory rows, telemetry and effect intents change together on deletion.
#[derive(Debug, Default)]
struct DirectoryState {
    sessions: BTreeMap<String, StoredSession>,
    effects: BTreeMap<(SessionId, CallId), EffectEntry>,
    costs: BTreeMap<(String, u64), CostRecord>,
    requests: BTreeMap<String, RequestRecord>,
}

#[derive(Debug)]
struct EffectEntry {
    tool: String,
    done: bool,
    #[allow(dead_code)]
    is_error: Option<bool>,
}

impl InMemoryDirectory {
    fn state(&self) -> std::sync::MutexGuard<'_, DirectoryState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An empty directory.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl SessionDirectory for InMemoryDirectory {
    async fn sessions(&self) -> Result<Vec<StoredSession>> {
        let mut sessions: Vec<StoredSession> = self.state().sessions.values().cloned().collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.created_at));
        Ok(sessions)
    }

    async fn save_session(&self, session: &StoredSession) -> Result<()> {
        self.state()
            .sessions
            .insert(session.key.clone(), session.clone());
        Ok(())
    }

    async fn delete_session(&self, key: &str) -> Result<()> {
        let mut state = self.state();
        let removed = state.sessions.remove(key);
        state.costs.retain(|(session, _), _| session != key);
        state.requests.retain(|_, record| record.session != key);
        if let Some(removed) = removed {
            state.effects.retain(|(id, _), _| *id != removed.norte);
        }
        Ok(())
    }

    async fn clear_data(&self) -> Result<()> {
        *self.state() = DirectoryState::default();
        Ok(())
    }

    async fn repair_interrupted(&self) -> Result<usize> {
        let mut state = self.state();
        let sessions = &mut state.sessions;
        let mut repaired: usize = 0;
        for session in sessions.values_mut() {
            if session.phase == Phase::Running {
                session.phase = Phase::Idle;
                repaired = repaired.saturating_add(1);
            }
        }
        Ok(repaired)
    }
}

#[async_trait]
impl RequestLedger for InMemoryDirectory {
    async fn record_cost(&self, record: &CostRecord) -> Result<()> {
        self.state()
            .costs
            .insert((record.session.clone(), record.index), record.clone());
        Ok(())
    }

    async fn costs(&self, session: Option<&str>) -> Result<Vec<CostRecord>> {
        let state = self.state();
        let costs = &state.costs;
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
        self.state()
            .requests
            .insert(record.id.clone(), record.clone());
        Ok(())
    }

    async fn requests(&self, session: Option<&str>) -> Result<Vec<RequestRecord>> {
        let state = self.state();
        let requests = &state.requests;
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
        let state = self.state();
        let requests = &state.requests;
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
        let state = self.state();
        let requests = &state.requests;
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
}

#[async_trait]
impl EffectLog for InMemoryDirectory {
    async fn effect_started(
        &self,
        session: SessionId,
        call_id: CallId,
        tool: &str,
        _epoch: &str,
    ) -> Result<()> {
        self.state().effects.insert(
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
        if let Some(entry) = self.state().effects.get_mut(&(session, call_id)) {
            entry.done = true;
            entry.is_error = Some(is_error);
        }
        Ok(())
    }

    async fn unfinished_effects(&self) -> Result<Vec<PendingEffect>> {
        Ok(self
            .state()
            .effects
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
