//! Logical session membership and the reverse index of current engine conversations.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use norte::SessionId;
use norte_code_wire::SessionKey;

use super::ServiceError;
use super::session_parts::{DurableSession, EphemeralSession};

/// State associated with a logical key. Only its registry may rebind the
/// engine conversation after construction, atomically with the reverse index.
#[derive(Debug)]
pub(super) struct SessionRecord {
    engine: SessionId,
    write: Arc<tokio::sync::Mutex<()>>,
    pub(super) durable: DurableSession,
    pub(super) live: EphemeralSession,
}

impl SessionRecord {
    pub(super) fn new(engine: SessionId, durable: DurableSession, live: EphemeralSession) -> Self {
        Self {
            engine,
            write: Arc::default(),
            durable,
            live,
        }
    }

    pub(super) fn id(&self) -> SessionId {
        self.engine
    }

    pub(super) fn phase(&self) -> norte_code_wire::Phase {
        self.live.phase
    }
}

#[derive(Default)]
pub(super) struct SessionRegistry(Mutex<Index>);

#[derive(Default)]
struct Index {
    records: BTreeMap<SessionKey, SessionRecord>,
    owners: BTreeMap<SessionId, SessionKey>,
}

impl SessionRegistry {
    pub(super) fn read<T>(
        &self,
        key: &SessionKey,
        f: impl FnOnce(&SessionRecord) -> T,
    ) -> Option<T> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .records
            .get(key)
            .map(f)
    }

    pub(super) fn edit<T>(
        &self,
        key: &SessionKey,
        f: impl FnOnce(&mut SessionRecord) -> T,
    ) -> Option<T> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .records
            .get_mut(key)
            .map(f)
    }

    pub(super) fn require_mut<T>(
        &self,
        key: &SessionKey,
        f: impl FnOnce(&mut SessionRecord) -> T,
    ) -> Result<T, ServiceError> {
        self.edit(key, f)
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))
    }

    pub(super) fn inspect<T>(
        &self,
        f: impl FnOnce(&BTreeMap<SessionKey, SessionRecord>) -> T,
    ) -> T {
        f(&self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .records)
    }

    /// Acquires the single writer for one logical directory row, without holding
    /// the registry lock. The row snapshot is taken after acquiring this permit.
    pub(super) async fn writer(
        &self,
        key: &SessionKey,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, ServiceError> {
        let write = self
            .read(key, |record| Arc::clone(&record.write))
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        Ok(write.lock_owned().await)
    }

    pub(super) fn key_for(&self, id: SessionId) -> Option<SessionKey> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .owners
            .get(&id)
            .cloned()
    }

    pub(super) fn register(
        &self,
        key: SessionKey,
        record: SessionRecord,
    ) -> Result<(), ServiceError> {
        let mut index = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let id = record.id();
        if index.owners.get(&id).is_some_and(|owner| owner != &key) {
            return Err(ServiceError::History(format!(
                "engine conversation {id} already belongs to another session"
            )));
        }
        if let Some(previous) = index.records.insert(key.clone(), record) {
            index.owners.remove(&previous.id());
        }
        index.owners.insert(id, key);
        Ok(())
    }

    pub(super) fn remove_current(
        &self,
        key: &SessionKey,
        engine: SessionId,
    ) -> Option<SessionRecord> {
        let mut index = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if index.owners.get(&engine) != Some(key) {
            return None;
        }
        let record = index.records.remove(key)?;
        index.owners.remove(&engine);
        Some(record)
    }

    pub(super) fn replace_conversation(
        &self,
        key: &SessionKey,
        old: SessionId,
        new: SessionId,
        update: impl FnOnce(&mut SessionRecord),
    ) -> Result<(), ServiceError> {
        let mut index = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if index.owners.get(&old) != Some(key) || index.owners.contains_key(&new) {
            return Err(ServiceError::Compaction(
                "the session's conversation changed during compaction".to_owned(),
            ));
        }
        let record = index
            .records
            .get_mut(key)
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        record.engine = new;
        update(record);
        index.owners.remove(&old);
        index.owners.insert(new, key.clone());
        Ok(())
    }
}
