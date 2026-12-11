//! Child stop and wait tools.

use std::sync::Arc;

use super::super::command::ChildCommand;
use crate::service::Service;
use async_trait::async_trait;
use norte::{ToolContext, ToolOutput};
use norte_code_wire::ChildState;

use super::super::{
    DeleteArgs, ResolvedChild, StopArgs, StopMode, answer, child_not_found, phase_of,
    registered_child_state, resolve_child, updates::emit_child_state,
};
use crate::service::subagent_views::ChildStateView;

mod arguments;
pub(super) use arguments::{validate_stop_args, validate_wait_args};

#[async_trait]
impl ChildCommand<StopArgs> for Service {
    #[allow(clippy::too_many_lines)]
    async fn execute(
        self: Arc<Self>,
        context: &ToolContext,
        args: StopArgs,
    ) -> norte::Result<ToolOutput> {
        if let Some(error) = validate_stop_args(&args) {
            return Ok(ToolOutput::error(error));
        }
        let ResolvedChild { parent_key, child } =
            match resolve_child(context, &self, "stop_agent", &args.child_session_id) {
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
                state: registered_child_state(&registered, phase_of(&self, &child)),
            })));
        }
        let timeout = std::time::Duration::from_secs(args.timeout_s.unwrap_or(30));
        {
            let Ok(_writer) = self.sessions.writer(&child).await else {
                return Ok(ToolOutput::error(child_not_found(&child)));
            };
            self.children.clear_pending_messages(&parent_key, &child);
            self.sync_child_queue(&parent_key, &child);
        }
        if mode == StopMode::Kill {
            if let Some(cancel) = &registered.cancel {
                cancel.cancel();
            }
            self.cancel_turn(&child);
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
                    self.cancel_turn(&child);
                    break;
                }
            }
        }
        if let Ok((nid, _, _)) = self.require_record(&child) {
            self.jobs.cancel_session(nid);
        }
        // The registration said Stopped only once the child no longer runs:
        // signalling a cancel is not the same as the turn being over, and a
        // child reported stopped while it still works has no owner.
        let deadline = tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| {
                norte::Error::InvalidInput("timeout exceeds the clock range".to_owned())
            })?;
        while phase_of(&self, &child).is_some_and(|phase| phase != norte_code_wire::Phase::Idle)
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        {
            let Ok(_writer) = self.sessions.writer(&child).await else {
                return Ok(ToolOutput::error(child_not_found(&child)));
            };
            self.children.mark_stopped(&parent_key, &child);
            self.sync_child_queue(&parent_key, &child);
        }
        // A question the child asked can no longer be answered once it is
        // stopped; leaving it pending would make its next turn refuse new
        // questions with DELEGATOR_QUESTION_PENDING.
        let had_question = self.take_pending_question(&child).is_some();
        if had_question {
            let _ = self.persist(&child).await;
        }
        self.set_child_terminal(&child, false);
        emit_child_state(
            &self,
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

#[async_trait]
impl ChildCommand<DeleteArgs> for Service {
    async fn execute(
        self: Arc<Self>,
        context: &ToolContext,
        args: DeleteArgs,
    ) -> norte::Result<ToolOutput> {
        let ResolvedChild { parent_key, child } =
            match resolve_child(context, &self, "delete_agent", &args.child_session_id) {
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
        match self.delete(&child).await {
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
