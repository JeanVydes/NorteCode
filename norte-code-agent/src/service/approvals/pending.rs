//! Trusted host control surface. An unconnected/headless session fails closed.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use norte::id::{CallId, SessionId};
use norte_code_wire::SessionKey;
use tokio::sync::{broadcast, oneshot};
use uuid::Uuid;

use crate::service::{Service, ServiceError};

const DECISION_TIMEOUT: Duration = Duration::from_secs(60);
const RECONCILE_INTERVAL: Duration = Duration::from_millis(150);
const PENDING_LIMIT: usize = 256;
const MAX_ARGUMENT_BYTES: usize = 64 * 1024;

/// Check before cloning arguments into the independently retained prompt.
pub(super) fn bounded_arguments(value: &serde_json::Value) -> Result<serde_json::Value, String> {
    struct Budget(usize);
    impl std::io::Write for Budget {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(buf.len())
                .ok_or_else(|| std::io::Error::other("approval argument limit exceeded"))?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(MAX_ARGUMENT_BYTES), value)
        .map_err(|_| "approval arguments exceed 64 KiB".to_owned())?;
    Ok(value.clone())
}

/// Exact effective invocation. Arguments are for the verified session
/// controller only; never log, persist or export this structure to telemetry.
#[derive(Clone)]
pub struct PendingApproval {
    /// Random id assigned by the host for this specific decision.
    pub id: Uuid,
    /// Logical turn number.
    pub turn: u64,
    /// Invocation id assigned to the tool call.
    pub call: CallId,
    /// Display name in the request.
    pub name: String,
    /// Registered origin and contract identity.
    pub identity: String,
    /// The admitted connection when this tool belongs to a live MCP resource.
    pub resource_generation: Option<Uuid>,
    /// Actual wire arguments. Tools define their own schemas.
    pub arguments: serde_json::Value,
    /// Revision of the static configuration used when asking.
    pub config_revision: u64,
}

/// Grant associated with exactly one responder lease. An in-process trusted
/// caller has no connection lease; a network decision must supply one.
pub(super) struct Consent {
    deadline: Instant,
    lease: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}
impl Consent {
    pub(super) fn current(&self) -> bool {
        Instant::now() < self.deadline && self.lease.as_ref().is_none_or(|active| active())
    }
}

struct Resolution {
    allow: bool,
    lease: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

struct Entry {
    session: SessionId,
    request: PendingApproval,
    deadline: Instant,
    response: oneshot::Sender<Resolution>,
}

#[derive(Default)]
struct State {
    entries: BTreeMap<Uuid, Entry>,
    watchers: BTreeMap<SessionId, broadcast::Sender<()>>,
}

#[derive(Default)]
pub(super) struct Pending(Mutex<State>);

impl Pending {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn subscribe(&self, session: SessionId) -> broadcast::Receiver<()> {
        let mut state = self.state();
        state.watchers.retain(|_, s| s.receiver_count() != 0);
        state
            .watchers
            .entry(session)
            .or_insert_with(|| broadcast::channel(1).0)
            .subscribe()
    }

    pub(super) async fn ask(
        &self,
        session: SessionId,
        request: PendingApproval,
        current: impl Fn() -> bool + Send,
    ) -> Result<Consent, String> {
        let id = request.id;
        let deadline = Instant::now()
            .checked_add(DECISION_TIMEOUT)
            .ok_or_else(|| "approval deadline is unavailable".to_owned())?;
        let (tx, mut rx) = oneshot::channel();
        {
            let mut state = self.state();
            if state.entries.len() >= PENDING_LIMIT {
                return Err("approval capacity reached".to_owned());
            }
            let watcher = state
                .watchers
                .get(&session)
                .filter(|s| s.receiver_count() > 0)
                .ok_or_else(|| {
                    "approval required; no authorized responder for this session".to_owned()
                })?
                .clone();
            state.entries.insert(
                id,
                Entry {
                    session,
                    request,
                    deadline,
                    response: tx,
                },
            );
            let _ = watcher.send(());
        }
        // Includes cancellation and task abandonment; never restore grants.
        let _withdraw = Withdrawal(self, id);
        let mut reconcile = tokio::time::interval(RECONCILE_INTERVAL);
        loop {
            tokio::select! {
                biased;
                reply = &mut rx => return match reply {
                    Ok(Resolution{allow:true,lease}) if current() && Instant::now() < deadline => Ok(Consent{deadline,lease}),
                    _ => Err("approval denied, expired or withdrawn".to_owned()),
                },
                _ = reconcile.tick() => {
                    if !current() || Instant::now() >= deadline {
                        return Err("approval expired or policy changed".to_owned());
                    }
                    if self.state().watchers.get(&session).is_none_or(|channel|channel.receiver_count()==0) {
                        return Err("approval responder disconnected".to_owned());
                    }
                }
            }
        }
    }
}

struct Withdrawal<'a>(&'a Pending, Uuid);

impl Drop for Withdrawal<'_> {
    fn drop(&mut self) {
        self.0.state().entries.remove(&self.1);
    }
}

impl Service {
    /// Subscribes a trusted responder for one session. Each signal means
    /// re-read pending approvals. Transport adapters must authenticate the
    /// session controller before subscribing, inspecting or resolving.
    ///
    /// # Errors
    /// Returns an error for an unknown session.
    pub fn watch_approvals(
        &self,
        key: &SessionKey,
    ) -> Result<broadcast::Receiver<()>, ServiceError> {
        let (session, _, _) = self.require_record(key)?;
        Ok(self.approval_rules.pending.subscribe(session))
    }

    /// Lists only unexpired, unresolved approvals belonging to this session.
    ///
    /// # Errors
    /// Returns an error for an unknown session.
    pub fn pending_approvals(
        &self,
        key: &SessionKey,
    ) -> Result<Vec<PendingApproval>, ServiceError> {
        self.pending_approvals_bounded(key, PENDING_LIMIT)
    }

    /// Read at most `limit` pending items, applying the bound before copying tool arguments.
    /// # Errors
    /// Returns an error for an unknown session.
    pub fn pending_approvals_bounded(
        &self,
        key: &SessionKey,
        limit: usize,
    ) -> Result<Vec<PendingApproval>, ServiceError> {
        let (session, _, _) = self.require_record(key)?;
        Ok(self
            .approval_rules
            .pending
            .state()
            .entries
            .values()
            .filter(|entry| entry.session == session && entry.deadline > Instant::now())
            .take(limit)
            .map(|entry| entry.request.clone())
            .collect())
    }

    /// Answers one pending invocation, consuming its host id atomically.
    /// The principal must come from authenticated host context, never from
    /// agent arguments. This method cannot change any reusable rule.
    ///
    /// # Errors
    /// Returns an error for an unknown session or an expired or resolved id.
    pub fn resolve_approval(
        &self,
        key: &SessionKey,
        id: Uuid,
        allow: bool,
        principal: &str,
    ) -> Result<(), ServiceError> {
        self.resolve_approval_with_lease(key, id, allow, principal, None)
    }

    /// Resolve through a verified host transport. Reject a stale controller
    /// before consuming the pending id. The lease is independently rechecked
    /// at final dispatch; revocation cannot leave behind a usable grant.
    /// Trusted in-process callers may omit the connection-specific check.
    ///
    /// # Errors
    /// The same rules as [`Self::resolve_approval`] apply.
    pub fn resolve_approval_with_lease(
        &self,
        key: &SessionKey,
        id: Uuid,
        allow: bool,
        principal: &str,
        lease: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    ) -> Result<(), ServiceError> {
        if principal.trim().is_empty() {
            return Err(ServiceError::Approval(
                "controller identity required".to_owned(),
            ));
        }
        // Never invoke an external lease callback under the pending-state lock.
        if lease.as_ref().is_some_and(|current| !current()) {
            return Err(ServiceError::Approval(
                "controller lease expired".to_owned(),
            ));
        }
        let (session, _, _) = self.require_record(key)?;
        let mut state = self.approval_rules.pending.state();
        if !state
            .entries
            .get(&id)
            .is_some_and(|e| e.session == session && e.deadline > Instant::now())
        {
            return Err(ServiceError::Approval(
                "no pending approval for this session".to_owned(),
            ));
        }
        let entry = state
            .entries
            .remove(&id)
            .ok_or_else(|| ServiceError::Approval("approval withdrawn".to_owned()))?;
        entry
            .response
            .send(Resolution { allow, lease })
            .map_err(|_| ServiceError::Approval("approval withdrawn".to_owned()))?;
        tracing::info!(%id, %session, %principal, allow, "tool invocation decision");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_ARGUMENT_BYTES, bounded_arguments};

    #[test]
    fn approval_prompt_budget_measures_encoded_arguments() {
        let normal = serde_json::Value::String("sample".repeat(1024));
        assert_eq!(bounded_arguments(&normal).as_ref(), Ok(&normal));
        let whole_document = serde_json::Value::String("a".repeat(MAX_ARGUMENT_BYTES));
        assert!(bounded_arguments(&whole_document).is_err());
    }
}
