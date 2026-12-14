//! Logical session membership and the reverse index of current engine conversations.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use norte::SessionId;
use norte_code_wire::SessionKey;

use super::ServiceError;
use super::configuration::ConfigReservation;
use super::session_parts::{DurableSession, EphemeralSession};

/// State associated with a logical key. Only its registry may rebind the
/// engine conversation after construction, atomically with the reverse index.
#[derive(Debug)]
pub(super) struct SessionRecord {
    engine: SessionId,
    write: Arc<tokio::sync::Mutex<()>>,
    opening: Weak<ConfigReservation>,
    pub(super) durable: DurableSession,
    pub(super) live: EphemeralSession,
}

impl SessionRecord {
    pub(super) fn new(engine: SessionId, durable: DurableSession, live: EphemeralSession) -> Self {
        Self {
            engine,
            write: Arc::default(),
            opening: Weak::new(),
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

    fn editable_route(&self) -> Result<SessionId, ServiceError> {
        // The index serializes installation, not release. A dead Weak can
        // never become live again, and checking it must not prolong a send.
        if self.opening.strong_count() != 0 {
            return Err(ServiceError::SessionBusy);
        }
        Ok(self.engine)
    }
}

#[derive(Clone, Default)]
pub(super) struct SessionRegistry(Arc<Mutex<Index>>);

#[derive(Default)]
struct Index {
    unavailable: BTreeSet<SessionKey>,
    records: BTreeMap<SessionKey, SessionRecord>,
    owners: BTreeMap<SessionId, SessionKey>,
}

impl SessionRegistry {
    /// Reserve both addresses without loading an execution record. Nothing may
    /// replace an unreadable binding with a default-profile session.
    pub(super) fn reserve_unavailable(
        &self,
        key: SessionKey,
        id: SessionId,
    ) -> Result<(), ServiceError> {
        let mut index = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if index.records.contains_key(&key)
            || index.owners.contains_key(&id)
            || !index.unavailable.insert(key.clone())
        {
            return Err(ServiceError::History(
                "conflicting stored session addresses".into(),
            ));
        }
        index.owners.insert(id, key);
        Ok(())
    }

    fn unavailable() -> ServiceError {
        ServiceError::History(
            "session unavailable: its stored agent binding could not be read or verified".into(),
        )
    }

    pub(super) fn lookup_error(&self, key: &SessionKey) -> ServiceError {
        if self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unavailable
            .contains(key)
        {
            Self::unavailable()
        } else {
            ServiceError::UnknownSession(key.to_string())
        }
    }

    pub(super) fn resolve(&self, key: &SessionKey) -> Result<SessionKey, ServiceError> {
        let index = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let live = &index.records;
        if live.contains_key(key) {
            return Ok(key.clone());
        }
        if index.unavailable.contains(key) {
            return Err(Self::unavailable());
        }
        let prefix = key.as_str();
        let matches: Vec<_> = live
            .keys()
            .chain(&index.unavailable)
            .filter(|k| k.as_str().starts_with(prefix))
            .collect();
        match matches.as_slice() {
            [only] if live.contains_key(*only) => Ok((*only).clone()),
            [_] => Err(Self::unavailable()),
            [] => Err(ServiceError::UnknownSession(prefix.to_owned())),
            many => Err(ServiceError::AmbiguousSession {
                prefix: prefix.to_owned(),
                matches: many.iter().map(ToString::to_string).collect(),
            }),
        }
    }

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

    pub(super) fn route_target(&self, key: &SessionKey) -> Result<SessionId, ServiceError> {
        self.read(key, SessionRecord::editable_route)
            .ok_or_else(|| self.lookup_error(key))?
    }

    // A switch may already have resolved its model or awaited storage. The
    // final check and mutation must share the lock that installs the opening.
    pub(super) fn edit_route(
        &self,
        key: &SessionKey,
        engine: SessionId,
        apply: impl FnOnce(&mut SessionRecord),
    ) -> Result<(), ServiceError> {
        self.require_mut(key, |record| {
            if record.editable_route()? != engine {
                return Err(ServiceError::SessionBusy);
            }
            apply(record);
            Ok(())
        })?
    }

    pub(super) fn reserve_route(
        &self,
        key: &SessionKey,
        engine: SessionId,
        opening: &Arc<ConfigReservation>,
    ) -> Result<(), ServiceError> {
        self.edit_route(key, engine, |record| {
            record.opening = Arc::downgrade(opening);
        })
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
        let index = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        index
            .owners
            .get(&id)
            .filter(|key| !index.unavailable.contains(key))
            .cloned()
    }

    pub(super) fn register(
        &self,
        key: SessionKey,
        record: SessionRecord,
    ) -> Result<(), ServiceError> {
        let mut index = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let id = record.id();
        if index.unavailable.contains(&key) {
            return Err(Self::unavailable());
        }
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
