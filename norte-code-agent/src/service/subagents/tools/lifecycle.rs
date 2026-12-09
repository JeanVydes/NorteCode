//! Child stop and wait tools.

use std::sync::Arc;

use async_trait::async_trait;
use norte::{FnExecutor, ToolContext, ToolOutput};
use norte_code_wire::ChildState;

use super::super::{
    DeleteArgs, MAX_STOP_REASON_CHARS, MAX_STOP_TIMEOUT_SECS, MAX_WAIT_TIMEOUT_SECS, ResolvedChild,
    Service, SharedChildren, SharedService, StopArgs, StopMode, WaitArgs, WaitTarget, answer,
    child_not_found, child_state_reason, emit_child_state, persist_child_terminal, phase_of,
    registered_child_state, resolve_child,
};
use crate::service::subagent_views::{ChildStateView, WaitView};

/// `stop_agent` (RFC 8.2.7): stop a child session.
///
/// `graceful` (default) lets its turn end; `kill` cancels it. While the
/// child's delegator is suspended, stopping fails with
/// `DELEGATOR_SUSPENDED` (RFC 8.2.11): a human has taken the child over.
pub(crate) struct StopAgent {
    children: SharedChildren,
    service: SharedService,
}

pub(super) fn validate_stop_args(args: &StopArgs) -> Option<String> {
    if let Some(reason) = args.reason.as_deref() {
        if reason.trim().is_empty() {
            return Some("INVALID_REASON: reason must contain text or be omitted.".to_owned());
        }
        let chars = reason.chars().count();
        if chars > MAX_STOP_REASON_CHARS {
            return Some(format!(
                "REASON_TOO_LONG: reason is {chars} characters; the limit is {MAX_STOP_REASON_CHARS}. Use a short explanation."
            ));
        }
    }
    if let Some(timeout) = args.timeout_s
        && !(1..=MAX_STOP_TIMEOUT_SECS).contains(&timeout)
    {
        return Some(format!(
            "INVALID_TIMEOUT: stop_agent.timeout_s must be between 1 and {MAX_STOP_TIMEOUT_SECS} seconds; received {timeout}. Omit it for the 30-second default."
        ));
    }
    None
}

pub(super) fn validate_wait_args(args: &WaitArgs) -> Option<String> {
    if let Some(timeout) = args.timeout_s
        && timeout > MAX_WAIT_TIMEOUT_SECS
    {
        return Some(format!(
            "INVALID_TIMEOUT: wait_agent.timeout_s must be between 0 and {MAX_WAIT_TIMEOUT_SECS} seconds; received {timeout}. Use 0 for an immediate status check or omit it for the 300-second default."
        ));
    }
    None
}

impl StopAgent {
    /// A stopper over the shared child registry.
    pub(crate) fn new(children: SharedChildren, service: SharedService) -> Self {
        Self { children, service }
    }

    /// Turns the tool into a declaration the core registry accepts.
    pub(crate) fn into_declaration(self) -> norte::ToolDeclaration<StopArgs> {
        norte::ToolDeclaration::new(
            "stop_agent",
            norte_code_prompts::TOOL_STOP_AGENT,
            Arc::new(self),
        )
    }
}

#[async_trait]
impl FnExecutor<StopArgs, ToolOutput> for StopAgent {
    async fn call(&self, _args: StopArgs) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::error("stop_agent needs a session"))
    }

    #[allow(clippy::too_many_lines)]
    async fn call_with_context(
        &self,
        context: &ToolContext,
        args: StopArgs,
    ) -> norte::Result<ToolOutput> {
        if let Some(error) = validate_stop_args(&args) {
            return Ok(ToolOutput::error(error));
        }
        let ResolvedChild {
            service,
            parent_key,
            child,
        } = match resolve_child(context, &self.service, "stop_agent", &args.child_session_id) {
            Ok(resolved) => resolved,
            Err(output) => return Ok(output),
        };
        let Some(registered) = self.children.get(&parent_key, &child) else {
            return Ok(ToolOutput::error(child_not_found(&args.child_session_id)));
        };
        if registered.suspended {
            return Ok(ToolOutput::error(format!(
                "DELEGATOR_SUSPENDED: the delegator of `{}` is suspended; it cannot be stopped",
                args.child_session_id
            )));
        }
        let mode = args.mode.unwrap_or_default();
        if registered.is_terminal() {
            return Ok(ToolOutput::text(answer(&ChildStateView {
                child_session_id: child.as_str(),
                state: registered_child_state(&registered, phase_of(&service, &child)),
            })));
        }
        let timeout = std::time::Duration::from_secs(args.timeout_s.unwrap_or(30));
        self.children.clear_pending_messages(&parent_key, &child);
        if mode == StopMode::Kill {
            if let Some(cancel) = &registered.cancel {
                cancel.cancel();
            }
            service.cancel_turn(&child);
        } else if !registered.is_finished() {
            let deadline = tokio::time::Instant::now()
                .checked_add(timeout)
                .ok_or_else(|| {
                    norte::Error::InvalidInput("timeout exceeds the clock range".to_owned())
                })?;
            while self
                .children
                .state(&parent_key, &child)
                .is_none_or(|state| matches!(state, ChildState::Running))
            {
                let notified = registered.changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self
                    .children
                    .state(&parent_key, &child)
                    .is_some_and(|state| !matches!(state, ChildState::Running))
                {
                    break;
                }
                if tokio::time::timeout_at(deadline, &mut notified)
                    .await
                    .is_err()
                {
                    if let Some(cancel) = &registered.cancel {
                        cancel.cancel();
                    }
                    service.cancel_turn(&child);
                    break;
                }
            }
        }
        if let Ok((nid, _, _)) = service.require_record(&child) {
            service.jobs.cancel_session(nid);
        }
        // The registration said Stopped only once the child no longer runs:
        // signalling a cancel is not the same as the turn being over, and a
        // child reported stopped while it still works has no owner.
        let deadline = tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| {
                norte::Error::InvalidInput("timeout exceeds the clock range".to_owned())
            })?;
        while phase_of(&service, &child).is_some_and(|phase| phase != norte_code_wire::Phase::Idle)
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        self.children.mark_stopped(&parent_key, &child);
        // A question the child asked can no longer be answered once it is
        // stopped; leaving it pending would make its next turn refuse new
        // questions with DELEGATOR_QUESTION_PENDING.
        let had_question = service.take_pending_question(&child).is_some();
        if had_question {
            let _ = service.persist(&child).await;
        }
        persist_child_terminal(&service, &child, false);
        emit_child_state(
            &self.service,
            &parent_key,
            &child,
            ChildState::Stopped,
            norte_code_wire::ChildStateReason::StateChange,
        );
        Ok(ToolOutput::text(answer(&ChildStateView {
            child_session_id: child.as_str(),
            state: ChildState::Stopped,
        })))
    }
}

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

/// `wait_agent` (RFC 8.2.7): wait for a child to settle.
///
/// Waits for the child's turn-completion notification, or until `timeout_s`
/// (default 300). A child that already settled returns at once.
pub(crate) struct WaitAgent {
    children: SharedChildren,
    service: SharedService,
    /// Where this call publishes its detach token, so Ctrl-G can reach it.
    detaches: Arc<crate::service::detach::DetachRegistry>,
}

impl WaitAgent {
    /// A waiter over the shared child registry.
    pub(crate) fn new(
        children: SharedChildren,
        service: SharedService,
        detaches: Arc<crate::service::detach::DetachRegistry>,
    ) -> Self {
        Self {
            children,
            service,
            detaches,
        }
    }

    /// Turns the tool into a declaration the core registry accepts.
    pub(crate) fn into_declaration(self) -> norte::ToolDeclaration<WaitArgs> {
        norte::ToolDeclaration::new(
            "wait_agent",
            norte_code_prompts::TOOL_WAIT_AGENT,
            Arc::new(self),
        )
    }
}

#[async_trait]
impl FnExecutor<WaitArgs, ToolOutput> for WaitAgent {
    async fn call(&self, _args: WaitArgs) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::error("wait_agent needs a session"))
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        args: WaitArgs,
    ) -> norte::Result<ToolOutput> {
        if let Some(error) = validate_wait_args(&args) {
            return Ok(ToolOutput::error(error));
        }
        let resolved =
            match resolve_child(context, &self.service, "wait_agent", &args.child_session_id) {
                Ok(resolved) => resolved,
                Err(output) => return Ok(output),
            };
        let ResolvedChild {
            service,
            parent_key,
            child,
            ..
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
                &service,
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
        let phase = phase_of(&service, &child);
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

impl WaitAgent {
    /// Waits for the child to settle, for this call to be let go of, or for the
    /// child's own turn to be cancelled.
    async fn wait_for_settle(
        &self,
        service: &Arc<Service>,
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
            let registered_cancel = service.turns.cancellation(child);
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

/// `delete_agent`: remove a child and its session for good.
///
/// A `lifetime: session` child stays until it is deleted, so this is how it is
/// removed. Only a child that is not running may be deleted: its conversation
/// is being written while it runs, and a delete would race that write.
pub(crate) struct DeleteAgent {
    children: SharedChildren,
    service: SharedService,
}

impl DeleteAgent {
    /// A deleter over the shared child registry.
    pub(crate) fn new(children: SharedChildren, service: SharedService) -> Self {
        Self { children, service }
    }

    /// Turns the tool into a declaration the core registry accepts.
    pub(crate) fn into_declaration(self) -> norte::ToolDeclaration<DeleteArgs> {
        norte::ToolDeclaration::new(
            "delete_agent",
            norte_code_prompts::TOOL_DELETE_AGENT,
            Arc::new(self),
        )
    }
}

#[async_trait]
impl FnExecutor<DeleteArgs, ToolOutput> for DeleteAgent {
    async fn call(&self, _args: DeleteArgs) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::error("delete_agent needs a session"))
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        args: DeleteArgs,
    ) -> norte::Result<ToolOutput> {
        let ResolvedChild {
            service,
            parent_key,
            child,
        } = match resolve_child(
            context,
            &self.service,
            "delete_agent",
            &args.child_session_id,
        ) {
            Ok(resolved) => resolved,
            Err(output) => return Ok(output),
        };
        let Some(registered) = self.children.get(&parent_key, &child) else {
            return Ok(ToolOutput::error(child_not_found(&args.child_session_id)));
        };
        if !registered.is_finished() {
            return Ok(ToolOutput::error(format!(
                "CHILD_NOT_ACTIVE: `{}` is still running; stop it first with stop_agent",
                args.child_session_id
            )));
        }
        match service.delete(&child).await {
            Ok(()) => {
                self.children.remove(&parent_key, &child);
                Ok(ToolOutput::text(format!(
                    "Deleted subagent `{}` and its session.",
                    args.child_session_id
                )))
            }
            Err(error) => Ok(ToolOutput::error(format!(
                "delete_agent: could not delete `{}`: {error}",
                args.child_session_id
            ))),
        }
    }
}
