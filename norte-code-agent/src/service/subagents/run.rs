//! Running waited and detached child turns.

use async_trait::async_trait;
use norte::{FnExecutor, ToolContext, ToolOutput};

use super::{
    DetachedRun, Steered, SubagentArgs, SubagentRequest, SubagentTool, emit_child_update,
    outcome_to_output, parent_key, report, service_of, started, subagent_label,
};
use norte::Cancellation;
use std::sync::Arc;

impl SubagentTool {
    async fn spawn_detached(&self, run: DetachedRun) -> ToolOutput {
        let DetachedRun {
            parent,
            call_id,
            tool_call_id,
            label,
            args,
            cancel,
            token,
        } = run;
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
            let outcome = runner.run(request, Arc::clone(&cancel)).await;
            // The runner is done: the child's turn is over, whatever the job
            // does afterwards with its report. Holding the slot until the
            // report is steered would refuse new subagents while none runs.
            gate.release_slot();
            jobs.write_id(&job_id, &outcome.text);
            if cancel.is_cancelled() {
                jobs.cancel(&job_id);
            }
            // `finish` is a no-op for a job already marked terminal, so calling
            // it here closes a job the runner left open (a panicked or aborted
            // task) instead of leaving it `running` forever.
            jobs.finish(&job_id, outcome.is_error.then_some(1));
            let child = outcome
                .child
                .as_ref()
                .map(|child| child.as_str().to_owned());
            let mut message = Steered::new(
                format!("subagent:{job_id}"),
                report(&job_id, &outcome),
                Vec::new(),
                Vec::new(),
            );
            if let Some(child_session_id) = child {
                message = message.from(norte_code_wire::MessageOrigin::Child { child_session_id });
            }
            steering.push(parent, message);
            if let Some(service) = service_of(&service_slot) {
                service.schedule_auto_turn(parent);
            }
            emit_child_update(&children, &service_slot, parent, &outcome);
        });
        self.detaches.release(parent, &token);
        // The job id and the child id are two names for the same work, and the
        // detached answer used to give only the job: a parent that wanted to
        // inspect, message or stop the child had to hunt for the session.
        // The child is created at the start of the run, so this waits for that
        // registration and not for the turn.
        // A runner that never reports must not hold the answer: past this
        // wait the call still returns, with the job id alone.
        let child = tokio::time::timeout(std::time::Duration::from_secs(5), child_reported)
            .await
            .ok()
            .and_then(Result::ok);
        started(
            &id,
            &label,
            child.as_ref().map(norte_code_wire::SessionKey::as_str),
        )
    }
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
        if args
            .output_schema
            .as_ref()
            .is_some_and(|schema| !super::output_schema_is_supported(schema))
        {
            return Ok(ToolOutput::error(
                "OUTPUT_SCHEMA_UNSUPPORTED: use only the supported JSON Schema subset: type, enum, const, object and array constraints, string length, numeric bounds, description, title, $schema and $id",
            ));
        }
        let tool_call_id = call_id.to_string();
        // The delegation depth is the parent's depth plus one (RFC 8.2.4):
        // past the limit the call is an error the model reads, not a child
        // that cannot do anything.
        if let Some(service) = service_of(&self.service)
            && let Some(depth) = parent_key(&service, parent).map(|key| service.depth_of(&key))
        {
            let max_depth =
                u32::try_from(service.delegation_limits().max_depth).unwrap_or(u32::MAX);
            if depth >= max_depth {
                return Ok(ToolOutput::error(format!(
                    "BUDGET_EXCEEDED: maximum delegation depth ({max_depth}) reached at this session"
                )));
            }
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

        if args.detach {
            return Ok(self
                .spawn_detached(DetachedRun {
                    parent,
                    call_id,
                    tool_call_id,
                    label,
                    args,
                    cancel,
                    token,
                })
                .await);
        }

        // A waited call remains part of the parent turn and can be detached
        // by the user while it is running.
        let turn_cancelled = context.cancellation();
        let run = self.runner.run(
            SubagentRequest {
                prompt: args.prompt.clone(),
                title: args.title.clone(),
                parent,
                tool_call_id: tool_call_id.clone(),
                output_schema: args.output_schema.clone(),
                lifetime: args.lifetime,
                agent_id: args.agent_id.clone(),
                context_mode: args.context_mode,
                delete_after: args.delete_after,
                child_started: None,
            },
            Arc::clone(&cancel),
        );
        tokio::pin!(run);
        let outcome = tokio::select! {
            outcome = &mut run => outcome,
            () = token.cancelled() => {
                cancel.cancel();
                run.await
            },
            () = turn_cancelled.cancelled() => {
                cancel.cancel();
                run.await
            },
        };
        self.detaches.release(parent, &token);
        self.gate.release_slot();

        self.emit_child_update(parent, &outcome);
        Ok(outcome_to_output(outcome))
    }
}
