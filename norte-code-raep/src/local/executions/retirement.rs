//! A terminal projection is only a candidate until its exact checkpoint commits.
use super::{
    Arc, ExecutionId, Executions, HashMap, Mutex, ObservationCursor, ObservedTurn, PoisonError,
    Principal, RuntimeError, SessionId, Uuid, exact_id, unknown,
};
use std::sync::OnceLock;

pub(super) struct Retained {
    pub(super) principal: Principal,
    pub(super) session: SessionId,
    pub(super) reader: ObservedTurn,
    terminal: OnceLock<ObservationCursor>,
}

impl Retained {
    pub(super) fn record_terminal(&self, cursor: &ObservationCursor) -> Result<(), RuntimeError> {
        if self.terminal.get_or_init(|| cursor.clone()) != cursor {
            return Err(unknown());
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(in crate::local) struct Readers(Arc<Mutex<HashMap<Uuid, Arc<Retained>>>>);

impl Readers {
    pub(super) fn insert(
        &self,
        id: Uuid,
        principal: Principal,
        session: SessionId,
        reader: ObservedTurn,
    ) {
        let retained = Arc::new(Retained {
            principal,
            session,
            reader,
            terminal: OnceLock::new(),
        });
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id)
            .or_insert(retained);
    }

    pub(in crate::local) fn observer(
        &self,
    ) -> impl Fn(&SessionId, &ExecutionId, &ObservationCursor) + Send + Sync + 'static {
        let readers = Arc::downgrade(&self.0);
        move |session, execution, cursor| {
            let (Some(readers), Ok(id)) = (readers.upgrade(), exact_id(execution)) else {
                return;
            };
            // The checkpoint contains the unique reader namespace, not just an
            // offset. Compare and remove in one critical section, never by age.
            let retired = {
                let mut map = readers.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(current) = map.get(&id) else { return };
                if &current.session != session || current.terminal.get() != Some(cursor) {
                    return;
                }
                map.remove(&id)
            };
            // An in-flight next() retains its own permit until it returns.
            drop(retired);
        }
    }
}

impl Executions {
    pub(super) fn lookup(
        &self,
        execution: &ExecutionId,
    ) -> Result<Option<Arc<Retained>>, RuntimeError> {
        let id = exact_id(execution)?;
        Ok(self
            .readers
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .cloned())
    }
}
