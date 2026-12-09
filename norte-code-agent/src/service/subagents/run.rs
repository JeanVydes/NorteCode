//! Running a spawned child turn.

use async_trait::async_trait;
use norte::{FnExecutor, ToolContext, ToolOutput};

use crate::service::steering::Steered;
use norte::Cancellation;
use norte::SessionId;
use std::sync::Arc;

use super::{
    CallId, Gate, JobRegistry, SharedChildren, SharedService, Steering, SubagentArgs,
    SubagentOutcome, SubagentRequest, SubagentTool, emit_child_update, parent_key, report,
    service_of, started, subagent_label,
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
        } = run;
        let worker = match self.jobs.admit_worker() {
            Ok(worker) => worker,
            Err(error) => {
                self.gate.release_slot();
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
                self.gate.release_slot();
                self.detaches.release(parent, &token);
                return ToolOutput::error(error.to_string());
            }
        };
        let runner = Arc::clone(&self.runner);
        let jobs = Arc::clone(&self.jobs);
        let steering = Arc::clone(&self.steering);
        let children = Arc::clone(&self.children);
        let service_slot = Arc::clone(&self.service);
        let gate = Arc::clone(&self.gate);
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
        let job_id = id.clone();
        tokio::spawn(async move {
            worker
                .run(&cancel, async {
                    let outcome = runner.run(request, Arc::clone(&cancel)).await;
                    finish_job(
                        &jobs,
                        &steering,
                        &children,
                        &service_slot,
                        &gate,
                        &job_id,
                        parent,
                        &cancel,
                        &outcome,
                    );
                })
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

/// Closes a job with what its run produced: the report for the model, the job's
/// own state, and the child update.
#[allow(clippy::too_many_arguments)]
fn finish_job(
    jobs: &JobRegistry,
    steering: &Steering,
    children: &SharedChildren,
    service_slot: &SharedService,
    gate: &Gate,
    job_id: &str,
    parent: SessionId,
    cancel: &Cancellation,
    outcome: &SubagentOutcome,
) {
    // The runner is done: the child's turn is over, whatever the job does
    // afterwards with its report. Holding the slot until the report is steered
    // would refuse new subagents while none runs.
    gate.release_slot();
    jobs.write_id(job_id, &outcome.text);
    if cancel.is_cancelled() {
        jobs.cancel(job_id);
    }
    // `finish` is a no-op for a job already marked terminal, so calling it
    // here closes a job the runner left open (a panicked or aborted task)
    // instead of leaving it `running` forever.
    jobs.finish(job_id, outcome.is_error.then_some(1));
    let child = outcome
        .child
        .as_ref()
        .map(|child| child.as_str().to_owned());
    let mut message = Steered::new(
        format!("subagent:{job_id}"),
        report(job_id, outcome),
        Vec::new(),
        Vec::new(),
    );
    if let Some(child_session_id) = child {
        message = message.from(norte_code_wire::MessageOrigin::Child { child_session_id });
    }
    steering.push(parent, message);
    if let Some(service) = service_of(service_slot) {
        service.schedule_auto_turn(parent);
    }
    emit_child_update(children, service_slot, parent, outcome);
}

impl SubagentTool {
    /// The depth error the model reads, past the configured nesting limit.
    fn check_depth(&self, parent: SessionId) -> Option<String> {
        let service = service_of(&self.service)?;
        let key = parent_key(&service, parent)?;
        let profile = match service.profile_for_session(&key) {
            Ok(config) => config,
            Err(error) => return Some(error.to_string()),
        };
        let depth = service.depth_of(&key);
        let max_depth = u32::try_from(
            profile
                .delegation
                .max_depth
                .min(service.delegation_limits().max_depth),
        )
        .unwrap_or(u32::MAX);
        (depth >= max_depth).then(|| {
            format!(
                "BUDGET_EXCEEDED: maximum delegation depth ({max_depth}) reached at this session"
            )
        })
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
        if let Some(message) = self.check_depth(parent) {
            return Ok(ToolOutput::error(message));
        }
        // The child settings are resolved here as well as by the runner: a
        // profile the parent may not delegate to must fail the call the model
        // made, not surface later as a message from a job already started.
        if let Some(service) = service_of(&self.service)
            && let Some(parent_key) = parent_key(&service, parent)
            && let Err(error) = service.subagent_settings(&parent_key, args.agent_id.as_deref())
        {
            return Ok(ToolOutput::error(error.to_string()));
        }
        if let Err(message) = self.gate.acquire() {
            return Ok(ToolOutput::error(message));
        }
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
}
