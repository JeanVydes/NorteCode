//! Child stop and wait tools.

use std::sync::Arc;

use async_trait::async_trait;
use norte::{FnExecutor, ToolContext, ToolOutput};
use norte_code_wire::ChildState;

use super::super::{
    DeleteArgs, MAX_STOP_REASON_CHARS, MAX_STOP_TIMEOUT_SECS, MAX_WAIT_TIMEOUT_SECS, RwLock,
    Service, SharedChildren, StopArgs, StopMode, WaitArgs, WaitTarget, answer, child_key,
    child_state_reason, emit_child_state, parent_key, persist_child_terminal, phase_of,
    registered_child_state, service_of,
};
use crate::service::subagent_views::{ChildStateView, WaitView};

/// `stop_agent` (RFC 8.2.7): stop a child session.
///
/// `graceful` (default) lets its turn end; `kill` cancels it. While the
/// child's delegator is suspended, stopping fails with
/// `DELEGATOR_SUSPENDED` (RFC 8.2.11): a human has taken the child over.
pub(crate) struct StopAgent {
    children: SharedChildren,
    service: Arc<RwLock<Option<Arc<Service>>>>,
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
    pub(crate) fn new(
        children: SharedChildren,
        service: Arc<RwLock<Option<Arc<Service>>>>,
    ) -> Self {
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
        let (Some(parent), Some(service)) = (context.session, service_of(&self.service)) else {
            return Ok(ToolOutput::error(
                "stop_agent needs a client attached: a child belongs to a parent session",
            ));
        };
        let Some(parent_key) = parent_key(&service, parent) else {
            return Ok(ToolOutput::error("stop_agent: parent session is unknown"));
        };
        let child = match child_key(&args.child_session_id) {
            Ok(child) => child,
            Err(error) => return Ok(ToolOutput::error(format!("INVALID_CHILD_ID: {error}"))),
        };
        let Some(registered) = self.children.get(&parent_key, &child) else {
            return Ok(ToolOutput::error(format!(
                "CHILD_NOT_FOUND: `{}` is not a child spawned by this session. Use list_agents to find a child_session_id you own.",
                args.child_session_id
            )));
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
            let deadline = tokio::time::Instant::now() + timeout;
            while !self
                .children
                .get(&parent_key, &child)
                .is_some_and(|child| child.is_finished())
            {
                let notified = registered.changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self
                    .children
                    .get(&parent_key, &child)
                    .is_some_and(|child| child.is_finished())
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
        let deadline = tokio::time::Instant::now() + timeout;
        while phase_of(&service, &child).is_some_and(|phase| phase != norte_code_wire::Phase::Idle)
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        self.children.mark_stopped(&parent_key, &child);
        // A question the child asked can no longer be answered once it is
        // stopped; leaving it pending would make its next turn refuse new
        // questions with DELEGATOR_QUESTION_PENDING.
        let had_question = {
            let mut sessions = service.lock_sessions();
            sessions
                .get_mut(&child)
                .and_then(|record| record.pending_delegator_question_id.take())
                .is_some()
        };
        if had_question {
            let _ = service.persist(&child).await;
        }
        persist_child_terminal(&service, &child, false);
        emit_child_state(
            &self.service,
            parent,
            &child,
            ChildState::Stopped,
            args.reason.as_deref().unwrap_or("state_change"),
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
    fn reached(self, child: &crate::service::delegator::Child) -> bool {
        match self {
            Self::Idle => child.is_finished(),
            Self::Finished => child.is_terminal(),
        }
    }
}

/// `wait_agent` (RFC 8.2.7): wait for a child to settle.
///
/// Waits for the child's turn-completion notification, or until `timeout_s`
/// (default 300). A child that already settled returns at once.
pub(crate) struct WaitAgent {
    children: SharedChildren,
    service: Arc<RwLock<Option<Arc<Service>>>>,
}

impl WaitAgent {
    /// A waiter over the shared child registry.
    pub(crate) fn new(
        children: SharedChildren,
        service: Arc<RwLock<Option<Arc<Service>>>>,
    ) -> Self {
        Self { children, service }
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
        let (Some(parent), Some(service)) = (context.session, service_of(&self.service)) else {
            return Ok(ToolOutput::error(
                "wait_agent needs a client attached: a child belongs to a parent session",
            ));
        };
        let Some(parent_key) = parent_key(&service, parent) else {
            return Ok(ToolOutput::error("wait_agent: parent session is unknown"));
        };
        let child = match child_key(&args.child_session_id) {
            Ok(child) => child,
            Err(error) => return Ok(ToolOutput::error(format!("INVALID_CHILD_ID: {error}"))),
        };
        let Some(child_record) = self.children.get(&parent_key, &child) else {
            return Ok(ToolOutput::error(format!(
                "CHILD_NOT_FOUND: `{}` is not a child spawned by this session. Use list_agents to find a child_session_id you own.",
                args.child_session_id
            )));
        };
        let until = match args.until.unwrap_or_default() {
            WaitTarget::Idle => WaitUntil::Idle,
            WaitTarget::Finished => WaitUntil::Finished,
        };
        let timeout = std::time::Duration::from_secs(args.timeout_s.unwrap_or(300));
        let deadline = tokio::time::Instant::now() + timeout;
        let changed = Arc::clone(&child_record.changed);
        let mut timed_out = false;
        loop {
            let current = self.children.get(&parent_key, &child);
            let complete = current.is_some_and(|child| until.reached(&child));
            if complete {
                break;
            }
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let current = self.children.get(&parent_key, &child);
            let complete = current.is_some_and(|child| until.reached(&child));
            if complete {
                break;
            }
            let cancellation = context.cancellation();
            tokio::select! {
                () = &mut notified => {}
                () = tokio::time::sleep_until(deadline) => {
                    timed_out = true;
                    break;
                }
                () = cancellation.cancelled() => {
                    return Ok(ToolOutput::error("CANCELLED: wait_agent was interrupted"));
                }
            }
        }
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
        })))
    }
}

/// `delete_agent`: remove a child and its session for good.
///
/// A `lifetime: session` child stays until it is deleted, so this is how it is
/// removed. Only a child that is not running may be deleted: its conversation
/// is being written while it runs, and a delete would race that write.
pub(crate) struct DeleteAgent {
    children: SharedChildren,
    service: Arc<RwLock<Option<Arc<Service>>>>,
}

impl DeleteAgent {
    /// A deleter over the shared child registry.
    pub(crate) fn new(
        children: SharedChildren,
        service: Arc<RwLock<Option<Arc<Service>>>>,
    ) -> Self {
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
        let (Some(parent), Some(service)) = (context.session, service_of(&self.service)) else {
            return Ok(ToolOutput::error(
                "delete_agent needs a client attached: a child belongs to a parent session",
            ));
        };
        let Some(parent_key) = parent_key(&service, parent) else {
            return Ok(ToolOutput::error("delete_agent: parent session is unknown"));
        };
        let child = match child_key(&args.child_session_id) {
            Ok(child) => child,
            Err(error) => return Ok(ToolOutput::error(format!("INVALID_CHILD_ID: {error}"))),
        };
        let Some(registered) = self.children.get(&parent_key, &child) else {
            return Ok(ToolOutput::error(format!(
                "CHILD_NOT_FOUND: `{}` is not a child spawned by this session. Use list_agents to find a child_session_id you own.",
                args.child_session_id
            )));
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
