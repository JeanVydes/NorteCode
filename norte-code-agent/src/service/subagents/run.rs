//! Running a spawned child turn.

use async_trait::async_trait;
use norte::{FnExecutor, ToolContext, ToolOutput};

use crate::service::steering::Steered;
use norte::Cancellation;
use norte::SessionId;
use std::sync::Arc;

use super::{
    CallId, JobRegistry, Permit, Slot, SpawnControl, SubagentArgs, SubagentOutcome,
    SubagentRequest, SubagentTool, connected, report, started, subagent_label,
};

/// How long a spawn waits for the child session id before answering without it.
///
/// The child is created at the start of the run, so this covers a slow store,
/// not the child's turn. Past it the answer names the tool call instead, which
/// is what `list_agents` lists the child by.
const SPAWN_REPORT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

impl SubagentTool {
    /// Spawns the child as a job and answers with both of its ids.
    ///
    /// There is one path: a spawn always becomes a job. Waiting for it is
    /// `wait_agent`'s job, so the tool does not grow a second mode whose only
    /// difference is whether the caller blocks.
    async fn spawn_job(&self, run: SpawnRun) -> ToolOutput {
        let SpawnRun {
            parent,
            call_id,
            tool_call_id,
            label,
            args,
            cancel,
            token,
            permit,
        } = run;
        let worker = match self.jobs.admit_worker() {
            Ok(worker) => worker,
            Err(error) => {
                self.detaches.release(parent, &token);
                return ToolOutput::error(error.to_string());
            }
        };
        let id = match self
            .jobs
            .try_start(parent, call_id, &label, Arc::clone(&cancel))
        {
            Ok(id) => id,
            Err(error) => {
                self.detaches.release(parent, &token);
                return ToolOutput::error(error.to_string());
            }
        };
        let runner = Arc::clone(&self.runner);
        let control = Arc::clone(&self.control);
        let (child_started, child_reported) = tokio::sync::oneshot::channel();
        let request = SubagentRequest {
            prompt: args.prompt,
            title: args.title,
            parent,
            tool_call_id: tool_call_id.clone(),
            output_schema: args.output_schema,
            lifetime: args.lifetime,
            agent_id: args.agent_id,
            context_mode: args.context_mode,
            delete_after: args.delete_after,
            child_started: Some(child_started),
        };
        let job = RunningChildJob::new(Arc::clone(&self.jobs), id.clone(), permit);
        tokio::spawn(async move {
            worker
                .run(
                    &cancel,
                    job.execute(runner, control, request, &cancel, None),
                )
                .await;
        });
        self.detaches.release(parent, &token);
        // The child is created at the start of the run, so this waits for that
        // registration and not for the turn: the job id alone would leave a
        // parent hunting for the session it wants to inspect or message.
        // A runner that never reports must not hold the answer.
        let child = tokio::time::timeout(SPAWN_REPORT_WAIT, child_reported)
            .await
            .ok()
            .and_then(Result::ok);
        started(
            &id,
            &label,
            child.as_ref().map(norte_code_wire::SessionKey::as_str),
            &tool_call_id,
        )
    }
}

/// Owns both admission and the registry row, even if a worker is dropped
/// before its first poll. Only the runner that owns this value can settle it.
pub(super) struct RunningChildJob {
    jobs: Arc<JobRegistry>,
    id: String,
    permit: Option<Permit>,
    settled: bool,
}

impl Drop for RunningChildJob {
    fn drop(&mut self) {
        if !self.settled {
            drop(self.permit.take());
            self.jobs.finish(&self.id, Some(1));
        }
    }
}

impl RunningChildJob {
    pub(super) fn new(jobs: Arc<JobRegistry>, id: String, permit: Permit) -> Self {
        Self {
            jobs,
            id,
            permit: Some(permit),
            settled: false,
        }
    }

    pub(super) async fn execute(
        self,
        runner: Arc<dyn super::SubagentRunner>,
        control: Slot<dyn SpawnControl>,
        request: SubagentRequest,
        cancel: &Arc<Cancellation>,
        settlement: Option<super::plugin_work::Settlement>,
    ) {
        let outcome = runner.run(request, Arc::clone(cancel)).await;
        self.finish(&control, cancel, &outcome, settlement).await;
    }

    async fn finish(
        mut self,
        control: &Slot<dyn SpawnControl>,
        cancel: &Cancellation,
        outcome: &SubagentOutcome,
        settlement: Option<super::plugin_work::Settlement>,
    ) {
        let Some(permit) = self.permit.take() else {
            return;
        };
        let jobs = &self.jobs;
        let job_id = &self.id;
        jobs.write_id(job_id, &outcome.text);
        if cancel.is_cancelled() {
            jobs.cancel(job_id);
        }
        let child = outcome
            .child
            .as_ref()
            .map(|child| child.as_str().to_owned());
        let mut message = Steered::new(
            format!("subagent:{job_id}"),
            settlement.as_ref().map_or_else(
                || report(job_id, outcome),
                super::plugin_work::Settlement::notice,
            ),
            Vec::new(),
            Vec::new(),
        );
        if let Some(child_session_id) = child {
            message = message.from(norte_code_wire::MessageOrigin::Child { child_session_id });
        }
        let parent = permit.parent().clone();
        let control = connected(control);
        if let Some(host) = control.as_ref() {
            Arc::clone(host).settled(outcome, permit).await;
        } else {
            drop(permit);
        }
        // Publish the durable outcome before the live job becomes terminal. Otherwise a
        // concurrent retry can see neither a running worker nor its committed result.
        let permission = match settlement {
            None => Some(Box::new(()) as crate::service::model_tools::HeldEffect),
            Some(settlement) => settlement
                .finish(cancel.is_cancelled(), outcome)
                .await
                .and_then(|authorize| authorize().ok()),
        };
        jobs.finish(job_id, outcome.is_error.then_some(1));
        self.settled = true;
        if let (Some(host), Some(_effect)) = (control, permission) {
            host.report(&parent, message);
        }
    }
}

/// The rejection of an output schema this host cannot enforce.
fn unsupported_schema(args: &SubagentArgs) -> Option<&'static str> {
    args.output_schema
        .as_ref()
        .is_some_and(|schema| !super::output_schema_is_supported(schema))
        .then_some(
            "OUTPUT_SCHEMA_UNSUPPORTED: use only the supported JSON Schema subset: type, enum, const, object and array constraints, string length, numeric bounds, description, title, $schema and $id",
        )
}

#[async_trait]
impl FnExecutor<SubagentArgs, ToolOutput> for SubagentTool {
    async fn call(&self, _args: SubagentArgs) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::error(
            "spawn_agent needs a client attached: a child session belongs to a parent one",
        ))
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        args: SubagentArgs,
    ) -> norte::Result<ToolOutput> {
        let (Some(parent), Some(call_id)) = (context.session, context.call_id) else {
            return Ok(ToolOutput::error(
                "spawn_agent needs a client attached: a child session belongs to a parent one",
            ));
        };
        if let Some(message) = unsupported_schema(&args) {
            return Ok(ToolOutput::error(message));
        }
        let tool_call_id = call_id.to_string();
        let Some(host) = connected(&self.control) else {
            return Ok(ToolOutput::error("spawn_agent: runtime unavailable"));
        };
        let permit = match host.reserve(parent, args.agent_id.as_deref()) {
            Ok(permit) => permit,
            Err(message) => return Ok(ToolOutput::error(message)),
        };
        let label = subagent_label(&args);
        let cancel = Arc::new(Cancellation::new());
        // The detach token this call watches, published so `Ctrl-G` reaches
        // it, like any other call of the session.
        let token = Arc::new(Cancellation::new());
        self.detaches.attach(parent, Arc::clone(&token));
        Ok(self
            .spawn_job(SpawnRun {
                parent,
                call_id,
                tool_call_id,
                label,
                args,
                cancel,
                token,
                permit,
            })
            .await)
    }
}

/// One spawn, ready to become a job.
struct SpawnRun {
    parent: SessionId,
    call_id: CallId,
    tool_call_id: String,
    label: String,
    args: SubagentArgs,
    cancel: Arc<Cancellation>,
    token: Arc<Cancellation>,
    permit: Permit,
}
