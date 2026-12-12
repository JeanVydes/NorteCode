//! Wait for the target child without blocking command dispatch or conflating detach with cancellation.
use super::lifecycle::validate_wait_args;
use crate::service::{
    Service,
    subagent_views::WaitView,
    subagents::{
        ResolvedChild, WaitArgs, WaitTarget, answer, child_not_found, child_state_reason,
        command::ChildCommand, phase_of, registered_child_state, resolve_child,
    },
};
use async_trait::async_trait;
use norte::{ToolContext, ToolOutput};
use norte_code_wire::ChildState;
use std::sync::Arc;
/// What `wait_agent` waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WaitUntil {
    /// The current turn ended, and the child can take another message.
    Idle,
    /// The child will not run again.
    Finished,
}

impl WaitUntil {
    fn reached_state(self, state: ChildState) -> bool {
        match self {
            Self::Idle => !matches!(state, ChildState::Running),
            Self::Finished => state.is_terminal(),
        }
    }
}

#[async_trait]
impl ChildCommand<WaitArgs> for Service {
    async fn execute(
        self: Arc<Self>,
        context: &ToolContext,
        args: WaitArgs,
    ) -> norte::Result<ToolOutput> {
        if let Some(error) = validate_wait_args(&args) {
            return Ok(ToolOutput::error(error));
        }
        let resolved = match resolve_child(context, &self, "wait_agent", &args.child_session_id) {
            Ok(resolved) => resolved,
            Err(output) => return Ok(output),
        };
        let ResolvedChild {
            parent_key, child, ..
        } = resolved;
        let Some(child_record) = self.children.get(&parent_key, &child) else {
            return Ok(ToolOutput::error(child_not_found(&args.child_session_id)));
        };
        let until = match args.until.unwrap_or_default() {
            WaitTarget::Idle => WaitUntil::Idle,
            WaitTarget::Finished => WaitUntil::Finished,
        };
        let timeout = std::time::Duration::from_secs(args.timeout_s.unwrap_or(300));
        let deadline = tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| {
                norte::Error::InvalidInput("timeout exceeds the clock range".to_owned())
            })?;
        let changed = Arc::clone(&child_record.changed);
        // The token this call watches: published so Ctrl-G can let it go, and
        // released however the wait ends.
        let detach = Arc::new(norte::Cancellation::new());
        self.detaches
            .attach(context.session.unwrap_or_default(), Arc::clone(&detach));
        let wait = self
            .wait_for_settle(
                &child,
                WaitScope {
                    parent: &parent_key,
                    until,
                    deadline,
                    changed,
                    context,
                    detach: &detach,
                },
            )
            .await;
        if let Some(session) = context.session {
            self.detaches.release(session, &detach);
        }
        let WaitEnd {
            timed_out,
            detached,
            interrupted,
        } = wait;

        let final_child = self.children.get(&parent_key, &child);
        let phase = phase_of(&self, &child);
        let state = final_child.as_ref().map_or(ChildState::Idle, |child| {
            registered_child_state(child, phase)
        });
        Ok(ToolOutput::text(answer(&WaitView {
            child_session_id: child.as_str(),
            state,
            reason: final_child
                .as_ref()
                .and_then(|child| child_state_reason(child, phase)),
            timed_out,
            detached,
            interrupted,
        })))
    }
}

/// What one `wait_agent` wait is watching.
struct WaitScope<'a> {
    parent: &'a norte_code_wire::SessionKey,
    until: WaitUntil,
    deadline: tokio::time::Instant,
    changed: Arc<tokio::sync::Notify>,
    context: &'a norte::ToolContext,
    detach: &'a norte::Cancellation,
}

/// How one `wait_agent` wait ended.
struct WaitEnd {
    timed_out: bool,
    detached: bool,
    interrupted: bool,
}

impl Service {
    /// Waits for the child to settle, for this call to be let go of, or for the
    /// child's own turn to be cancelled.
    async fn wait_for_settle(
        &self,
        child: &norte_code_wire::SessionKey,
        scope: WaitScope<'_>,
    ) -> WaitEnd {
        let WaitScope {
            parent: parent_key,
            until,
            deadline,
            changed,
            context,
            detach,
        } = scope;
        loop {
            match self.children.state(parent_key, child) {
                // The child was deleted while this waited: nothing will change
                // its state again, so the wait ends instead of hanging.
                None => {
                    return WaitEnd {
                        timed_out: false,
                        detached: false,
                        interrupted: false,
                    };
                }
                Some(state) if until.reached_state(state) => {
                    return WaitEnd {
                        timed_out: false,
                        detached: false,
                        interrupted: false,
                    };
                }
                Some(_) => {}
            }
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let complete = self
                .children
                .state(parent_key, child)
                .is_some_and(|state| until.reached_state(state));
            if complete {
                return WaitEnd {
                    timed_out: false,
                    detached: false,
                    interrupted: false,
                };
            }
            let cancellation = context.cancellation();
            // The child's own turn can be cancelled while this waits: its
            // token says so, since a cancelled turn may not notify the
            // registry at all. The registry's token exists only while a turn
            // is registered; the record's handle outlives it.
            let record_cancel = self
                .children
                .get(parent_key, child)
                .and_then(|child| child.cancel);
            let registered_cancel = self.turns.cancellation(child);
            let child_cancelled = async {
                match (record_cancel, registered_cancel) {
                    (Some(record), Some(registered)) => {
                        tokio::select! {
                            () = record.cancelled() => {}
                            () = registered.cancelled() => {}
                        }
                    }
                    (Some(record), None) => record.cancelled().await,
                    (None, Some(registered)) => registered.cancelled().await,
                    (None, None) => std::future::pending().await,
                }
            };
            tokio::select! {
                () = &mut notified => {}
                () = tokio::time::sleep_until(deadline) => {
                    return WaitEnd { timed_out: true, detached: false, interrupted: false };
                }
                () = cancellation.cancelled() => {
                    return WaitEnd { timed_out: false, detached: false, interrupted: true };
                }
                () = child_cancelled => {
                    return WaitEnd { timed_out: false, detached: false, interrupted: true };
                }
                () = detach.cancelled() => {
                    return WaitEnd { timed_out: false, detached: true, interrupted: false };
                }
            }
        }
    }
}
