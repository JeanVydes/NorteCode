//! The test-only journal implements the upstream contract directly. Each
//! operation retains its original transaction, validation and fence checks.
use super::{
    Admission, Binding, Error, Fingerprint, Journal, OperationKey, OperationReservation, SessionId,
};
use raep_ports::{
    BoxFuture, DurableSessionJournal, JournalEntry, JournalRecovery, OwnershipLease, PendingWork,
};
use raep_types_v2::Response;
use std::fmt;

impl<F> fmt::Debug for Journal<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Journal").finish_non_exhaustive()
    }
}

impl<F: Fn() -> i64 + Send + Sync> DurableSessionJournal for Journal<F> {
    fn acquire<'a>(
        &'a self,
        resource: &'a str,
        owner: &'a str,
        ttl_millis: i64,
    ) -> BoxFuture<'a, Result<OwnershipLease, Error>> {
        Box::pin(Journal::acquire(self, resource, owner, ttl_millis))
    }

    fn release<'a>(&'a self, lease: &'a OwnershipLease) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(Journal::release(self, lease))
    }

    fn recover<'a>(
        &'a self,
        session: &'a str,
        max_entries: usize,
        max_bytes: usize,
        max_operations: usize,
        token: u64,
    ) -> BoxFuture<'a, Result<JournalRecovery, Error>> {
        Box::pin(Journal::recover(
            self,
            session,
            max_entries,
            max_bytes,
            max_operations,
            token,
        ))
    }

    fn pending_work<'a>(
        &'a self,
        session: &'a str,
        max_operations: usize,
        token: u64,
    ) -> BoxFuture<'a, Result<PendingWork, Error>> {
        Box::pin(Journal::pending_work(self, session, max_operations, token))
    }

    fn append(&self, entry: JournalEntry, token: u64) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move { Journal::append(self, &entry, token).await })
    }

    fn append_and_settle_operation<'a>(
        &'a self,
        entry: JournalEntry,
        key: &'a OperationKey,
        fingerprint: &'a Fingerprint,
        outcome: &'a Response,
        recorded_at_millis: i64,
        token: u64,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            Journal::append_and_settle_operation(
                self,
                &entry,
                key,
                fingerprint,
                outcome,
                recorded_at_millis,
                token,
            )
            .await
        })
    }

    fn reserve_operation<'a>(
        &'a self,
        request: &'a OperationReservation,
        token: u64,
    ) -> BoxFuture<'a, Result<Admission, Error>> {
        Box::pin(Journal::reserve_operation(self, request, token))
    }

    fn settle_operation<'a>(
        &'a self,
        session: &'a SessionId,
        key: &'a OperationKey,
        fingerprint: &'a Fingerprint,
        outcome: &'a Response,
        recorded_at_millis: i64,
        token: u64,
    ) -> BoxFuture<'a, Result<(), Error>> {
        let binding = Binding {
            session,
            key,
            fingerprint,
        };
        Box::pin(Journal::settle_operation(
            self,
            binding,
            outcome,
            recorded_at_millis,
            token,
        ))
    }

    fn mark_operation_indeterminate<'a>(
        &'a self,
        session: &'a SessionId,
        key: &'a OperationKey,
        fingerprint: &'a Fingerprint,
        token: u64,
    ) -> BoxFuture<'a, Result<(), Error>> {
        let binding = Binding {
            session,
            key,
            fingerprint,
        };
        Box::pin(Journal::mark_operation_indeterminate(self, binding, token))
    }

    fn remove<'a>(&'a self, session: &'a str, token: u64) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(Journal::remove(self, session, token))
    }
}
