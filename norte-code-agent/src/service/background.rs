//! The shell call: one executor, waited for or let go of.
//!
//! There is one `shell` tool, and what distinguishes a call that holds the turn
//! from one that does not is a field on the request. `detach: true` lets the
//! model start something and carry on; the person at the keyboard can ask for the
//! same thing from outside with `Ctrl-G` while a call runs. Both end the same way:
//! the process is left running, it is registered as a job, `manage_jobs` can read
//! it and stop it, and what it writes afterwards reaches the model as a message
//! when the process ends.
//!
//! That is why the two paths are one wrapper, and why this module replaces the
//! two that used to exist. `shell_bg` was a second declaration over the same
//! executor, and the pair drifted apart in every place that had to name them: the
//! renderer, the tool list, the tests, the description the model reads. A field
//! says the same thing in one place, and the executor grew it in
//! `ShellRequest::detach`.
//!
//! What is left for this wrapper is the half the executor cannot do: a job has to
//! be registered, its output filed somewhere a reader can find it, and its end
//! reported to a model that has no tool call left to answer. The engine's own
//! progress sink reports into the running turn's channel, which is a live view of
//! a call that is being waited for; a call nobody waits for has no such channel,
//! so [`ShellProgress`] keeps the output in the registry instead.
//!
//! A detached process is not out of reach. The token a job is stopped with is a
//! token of its own, linked to the turn's, so `manage_jobs stop` kills the group
//! without touching the turn, and cancelling the turn still kills the call.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use async_trait::async_trait;
use norte::{
    CallId, Cancellation, FnExecutor, Part, ProgressSink, Result, SessionId, ToolContext,
    ToolDeclaration, ToolOutput, ToolProgress,
};
use norte_tools::{ShellLimits, ShellRequest};
use serde::Serialize;

use super::Service;
use super::detach::DetachRegistry;
use super::jobs::{JobRegistry, JobState, JobSummary, job_info};
use super::steering::{Steered, Steering};
use super::turn_helpers::clip_report;
use norte_code_wire::{JobLimits, JobStateExt, ServerEvent, ServerEventKind, SessionKey};

/// What a call hands back when it is detached before it has anything to show.
///
/// It is a normal tool result, which is the point: the conversation stays
/// coherent: a `tool_call` always has its `tool_result`: and the job reports
/// separately when it has something to say.
fn started(id: &str, script: &str) -> ToolOutput {
    let head: String = script
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(120)
        .collect();
    let mut output = ToolOutput::text(format!(
        "Job `{id}` is running in the background: {head}\n\n\
         Its output will arrive as a message when it ends. Use `manage_jobs` with \
         `action: check` and this id to read what it has written so far, or `action: stop` \
         to end it."
    ));
    // The TUI keeps this call on its running row until the job reports its end:
    // the structured value is how it knows the call was let go of, not answered.
    output.structured = Some(serde_json::json!({"code": "detached", "detached": true}));
    output
}

/// The shell's executor, with a job for every call that is let go of.
pub(super) struct ShellCalls {
    /// The executor being wrapped, with the host's limits already applied.
    inner: Arc<dyn FnExecutor<ShellRequest, ToolOutput>>,
    limits: ShellLimits,
    /// Where a running job is registered, so it can be read and stopped.
    jobs: Arc<JobRegistry>,
    /// How a job's result reaches the model when there is no call to answer.
    steering: Arc<Steering>,
    /// Where the running call's detach token is published, so `Ctrl-G` reaches it.
    detaches: Arc<DetachRegistry>,
    /// The service, so a finished job can start a turn of its own when the
    /// flag is on. Set the same way the subagent runner is, at startup.
    service: Arc<RwLock<Option<Arc<Service>>>>,
}

impl ShellCalls {
    /// Wraps `declaration`, so its calls can be waited for or let go of.
    #[cfg(test)]
    pub(super) fn declaration(
        declaration: ToolDeclaration<ShellRequest>,
        jobs: Arc<JobRegistry>,
        steering: Arc<Steering>,
        detaches: Arc<DetachRegistry>,
        service: Arc<RwLock<Option<Arc<Service>>>>,
    ) -> ToolDeclaration<ShellRequest> {
        Self::declaration_with_limits(
            declaration,
            ShellLimits::default(),
            jobs,
            steering,
            detaches,
            service,
        )
    }

    pub(super) fn declaration_with_limits(
        declaration: ToolDeclaration<ShellRequest>,
        limits: ShellLimits,
        jobs: Arc<JobRegistry>,
        steering: Arc<Steering>,
        detaches: Arc<DetachRegistry>,
        service: Arc<RwLock<Option<Arc<Service>>>>,
    ) -> ToolDeclaration<ShellRequest> {
        ToolDeclaration {
            name: declaration.name,
            description: declaration.description,
            parameters: declaration.parameters,
            executor: Arc::new(Self {
                inner: declaration.executor,
                limits,
                jobs,
                steering,
                detaches,
                service,
            }),
        }
    }
}

#[async_trait]
impl FnExecutor<ShellRequest, ToolOutput> for ShellCalls {
    async fn call(&self, request: ShellRequest) -> Result<ToolOutput> {
        // Without an engine there is no session to report into and no call to
        // attach a job to, so the only answer available is the executor's own.
        self.inner.call(request).await
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        mut request: ShellRequest,
    ) -> Result<ToolOutput> {
        let (Some(session), Some(call_id)) = (context.session, context.call_id) else {
            return self.inner.call_with_context(context, request).await;
        };
        // No bound only means anything for a call nobody waits for. A request
        // that asks for one and does not detach is asking to run forever while
        // the turn is held, which is the one shape the host refuses: it gets the
        // host's default instead, exactly as it did when the two shells had
        // different limits.
        if !request.detach && request.timeout_ms == Some(0) {
            request.timeout_ms = None;
        }
        let script = request.script.clone();
        let job_limits = job_limits(self.limits, &request);

        // The call runs under a token that either the turn or the job can
        // signal: the turn's cancellation is what `Escape` reaches, and the
        // job's is what `/jobs stop` and `Ctrl-C` reach. Linking them one way -
        // turn to job and not back: is what keeps stopping a job from stopping
        // a turn while leaving a running call cancellable the way it always was.
        let cancel = Arc::new(Cancellation::new());
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let (detached_tx, detached_rx) = tokio::sync::oneshot::channel::<()>();
        link_cancellation(
            Arc::clone(&cancel),
            context.cancellation(),
            done_rx,
            detached_rx,
        );

        // A call that asked to be detached is a job from the start, so the job
        // exists before the process has written anything. One that did not is a
        // job only if it is detached later, and then the sink below registers it
        // on the way past.
        let eager = request.detach;
        let id = if eager {
            match self
                .jobs
                .try_start(session, call_id, &script, Arc::clone(&cancel))
            {
                Ok(id) => Some(id),
                Err(error) => return Ok(ToolOutput::error(error.to_string())),
            }
        } else {
            None
        };
        if eager {
            request.detach = false;
        }

        // A foreground call publishes its detach token so `Ctrl-G` can reach it.
        let token = Arc::new(Cancellation::new());
        if !eager {
            self.detaches.attach(session, Arc::clone(&token));
        }

        let sink = Arc::new(ShellProgress {
            engine: context.progress(),
            jobs: Arc::clone(&self.jobs),
            steering: Arc::clone(&self.steering),
            service: Arc::clone(&self.service),
            session,
            call_id,
            script,
            job_limits,
            detach: (*token).clone(),
            cancel: Arc::clone(&cancel),
            eager,
            // How many closing chunks to expect before the job is over: the
            // reader reports one per stream it reads, and merging means there is
            // only one. A process that never started emits none, and is settled
            // below instead.
            open: AtomicU8::new(if request.merge_stderr { 1 } else { 2 }),
            closed: AtomicBool::new(false),
            reported: AtomicBool::new(false),
            terminal_result: Mutex::new(None),
            detach_error: Mutex::new(None),
            foreground_stdout: Mutex::new(String::new()),
            foreground_stderr: Mutex::new(String::new()),
            job: Mutex::new(id.clone()),
        });
        if let Some(id) = id.as_deref() {
            sink.started(id);
        }

        let scoped = context
            .clone()
            .with_cancellation((*cancel).clone())
            .with_detach(Cancellation::new())
            .with_progress(sink.clone());

        let (outcome_tx, outcome_rx) = tokio::sync::oneshot::channel();
        let inner = Arc::clone(&self.inner);
        let runner_sink = Arc::clone(&sink);
        let detaches = Arc::clone(&self.detaches);
        let runner_token = Arc::clone(&token);
        tokio::spawn(async move {
            let outcome = inner.call_with_context(&scoped, request).await;
            let was_detached = outcome.as_ref().is_ok_and(detached);
            runner_sink.set_terminal_result(if was_detached {
                None
            } else {
                outcome.as_ref().ok()
            });
            if !was_detached {
                runner_sink.closed.store(true, Ordering::Release);
            }
            let _ = done_tx.send(());
            detaches.release(session, &runner_token);
            runner_sink.finish();
            let _ = outcome_tx.send(outcome);
        });

        if eager && let Some(id) = id.as_ref() {
            return Ok(started(id, sink.script()));
        }

        await_or_detach(
            outcome_rx,
            token,
            detached_tx,
            Arc::clone(&self.detaches),
            session,
            sink,
        )
        .await
    }
}

async fn await_or_detach(
    outcome_rx: tokio::sync::oneshot::Receiver<Result<ToolOutput>>,
    token: Arc<Cancellation>,
    detached_tx: tokio::sync::oneshot::Sender<()>,
    detaches: Arc<DetachRegistry>,
    session: SessionId,
    sink: Arc<ShellProgress>,
) -> Result<ToolOutput> {
    tokio::select! {
            biased;
            outcome = outcome_rx => {
                let _ = detached_tx.send(());
                detaches.release(session, &token);
                if let Some(error) = sink.take_detach_error() {
                    return Ok(ToolOutput::error(error));
                }
                if outcome.is_err() {
                    sink.set_terminal_result(None);
                    sink.closed.store(true, Ordering::Release);
                    sink.finish();
                }
                outcome.map_err(|_| norte::Error::InvalidInput(
                    "shell runner dropped its result before reporting completion".to_owned()
                ))?
            }
            () = token.cancelled() => {
                if let Err(error) = sink.adopt() {
                    let _ = detached_tx.send(());
                    detaches.release(session, &token);
                    return Ok(ToolOutput::error(error.to_string()));
                }
                let id = sink.job_id().ok_or_else(|| norte::Error::InvalidInput(
                    "detached shell call did not register a job".to_owned()
                ))?;
                let _ = detached_tx.send(());
                detaches.release(session, &token);
                Ok(name_job(ToolOutput::text(sink.foreground_output()), &id))
            }
    }
}

fn link_cancellation(
    cancel: Arc<Cancellation>,
    turn: Cancellation,
    done: tokio::sync::oneshot::Receiver<()>,
    detached: tokio::sync::oneshot::Receiver<()>,
) {
    tokio::spawn(async move {
        tokio::select! {
            () = turn.cancelled() => cancel.cancel(),
            _ = done => {}
            _ = detached => {}
        }
    });
}

fn job_limits(limits: ShellLimits, request: &ShellRequest) -> JobLimits {
    let timeout = match request.timeout_ms {
        Some(0) if limits.allow_indefinite => None,
        None | Some(0) => Some(limits.default_timeout),
        Some(milliseconds) => {
            Some(std::time::Duration::from_millis(milliseconds).min(limits.max_timeout))
        }
    };
    let timeout_s = timeout.map(|duration| {
        duration
            .as_secs()
            .saturating_add(u64::from(duration.subsec_nanos() != 0))
    });
    let output_per_stream = request
        .max_output_bytes
        .unwrap_or(limits.max_output_bytes)
        .min(limits.max_output_bytes);
    let stream_count = if request.merge_stderr { 1 } else { 2 };
    let max_output_bytes = output_per_stream.saturating_mul(stream_count);
    JobLimits {
        timeout_s,
        max_output_bytes: Some(u64::try_from(max_output_bytes).unwrap_or(u64::MAX)),
    }
}

/// Whether a call's own output says it was let go of.
fn detached(output: &ToolOutput) -> bool {
    output
        .structured
        .as_ref()
        .and_then(|value| value.get("detached"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// Appends the job's name to what a let-go call returned.
///
/// The model is told which job now owns the rest of the output, because the text
/// it has is the part that arrived before the call went: without the name there
/// is nothing to hand `manage_jobs`.
fn name_job(mut output: ToolOutput, id: &str) -> ToolOutput {
    output.parts.push(Part::text(format!(
        "\nThe call was detached. Its process keeps running as job `{id}`: read what it has \
         written with `manage_jobs` (`action: check`), end it with `action: stop`, or wait for \
         its report when it ends."
    )));
    output
}

/// Where a shell call's output goes, and what makes it a job.
///
/// While a call is being waited for this is a pass-through: it delivers to the
/// sink the engine installed, so the client keeps its live view. Once the call is
/// let go of there is no live view to keep: the turn has moved on: so it files
/// the bytes in the job registry instead, where `manage_jobs` can find them. The
/// same moment is when the job is registered for a call that was not a job when
/// it started.
struct ShellProgress {
    /// The sink the engine installed, absent when nothing is rendering.
    engine: Option<Arc<dyn ProgressSink>>,
    jobs: Arc<JobRegistry>,
    steering: Arc<Steering>,
    /// The service, so a finished job can start a turn of its own when the
    /// flag is on. Read once per job end, not per chunk.
    service: Arc<RwLock<Option<Arc<Service>>>>,
    session: SessionId,
    call_id: CallId,
    script: String,
    job_limits: JobLimits,
    /// Signalled when the call is let go of.
    detach: Cancellation,
    /// The token `/jobs stop` signals.
    cancel: Arc<Cancellation>,
    /// Whether the call was a job before it ran.
    eager: bool,
    /// How many streams have still to close.
    open: AtomicU8,
    /// Whether every stream has closed, which is the process ending.
    closed: AtomicBool,
    /// Whether the end has been reported, so it is reported once.
    reported: AtomicBool,
    /// Exit code and timeout, made available after the streams close.
    terminal_result: Mutex<Option<(Option<i32>, bool)>>,
    /// Why a foreground call could not be adopted as a job.
    detach_error: Mutex<Option<String>>,
    /// Output written before a foreground call is detached by its caller.
    foreground_stdout: Mutex<String>,
    foreground_stderr: Mutex<String>,
    /// The job, once there is one.
    job: Mutex<Option<String>>,
}

impl ShellProgress {
    /// The script the call runs, for the answer that names the job.
    fn script(&self) -> &str {
        &self.script
    }

    /// The job this call belongs to, if it belongs to one.
    fn job_id(&self) -> Option<String> {
        self.job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn emit_service_event(&self, kind: ServerEventKind) {
        let service = self
            .service
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(service) = service {
            service.emit_delegation(ServerEvent {
                request_id: 0,
                session: Some(SessionKey::new(self.session.to_string())),
                kind,
            });
        }
    }

    fn started(&self, job_id: &str) {
        self.emit_service_event(ServerEventKind::JobStarted(norte_code_wire::JobInfo {
            id: job_id.to_owned(),
            label: self.script.clone(),
            tool_call_id: self.call_id.to_string(),
            started_at: u64::try_from(norte_code_protocol::time::now_millis()).unwrap_or(u64::MAX),
            limits: Some(self.job_limits.clone()),
            state: norte_code_wire::JobState::Running,
            exit_code: None,
            timed_out: false,
            elapsed_ms: 0,
            output: String::new(),
            dropped: false,
            output_bytes_total: 0,
        }));
    }

    /// Registers the job for a call that was not one when it started.
    ///
    /// It runs when a chunk arrives after the call was let go of, and again when
    /// the call returns: the second is what covers a process that says nothing
    /// afterwards, which no chunk would ever register.
    fn adopt(&self) -> std::result::Result<(), super::jobs::JobStartError> {
        {
            let mut job = self.job.lock().unwrap_or_else(PoisonError::into_inner);
            if job.is_some() {
                return Ok(());
            }
            let id = match self.jobs.try_start(
                self.session,
                self.call_id,
                &self.script,
                Arc::clone(&self.cancel),
            ) {
                Ok(id) => id,
                Err(error) => {
                    *self
                        .detach_error
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(error.to_string());
                    self.cancel.cancel();
                    return Err(error);
                }
            };
            *job = Some(id.clone());
            drop(job);
            self.started(&id);
        }
        // The streams may have closed before there was a job to end; now there
        // is one, so the end it missed is reported.
        self.finish();
        Ok(())
    }

    fn take_detach_error(&self) -> Option<String> {
        self.detach_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn set_terminal_result(&self, output: Option<&ToolOutput>) {
        let terminal = output.map_or((None, false), shell_terminal_result);
        *self
            .terminal_result
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(terminal);
    }

    fn record_foreground(&self, stream: norte::ToolStream, text: &str) {
        let output = if matches!(stream, norte::ToolStream::Stderr) {
            &self.foreground_stderr
        } else {
            &self.foreground_stdout
        };
        output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_str(text);
    }

    fn foreground_output(&self) -> String {
        let stdout = self
            .foreground_stdout
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let stderr = self
            .foreground_stderr
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if stderr.is_empty() {
            stdout
        } else if stdout.is_empty() {
            format!("[stderr]\n{stderr}")
        } else {
            format!("{stdout}\n[stderr]\n{stderr}")
        }
    }
}

impl ProgressSink for ShellProgress {
    fn send(&self, progress: ToolProgress) {
        // The call was let go of: it is a job now, and what it writes belongs to
        // whoever reads it later rather than to a turn that has moved on.
        let is_job = self.eager || self.detach.is_cancelled();
        if is_job {
            let _ = self.adopt();
        }
        if !progress.bytes.is_empty() {
            let text = String::from_utf8_lossy(&progress.bytes).into_owned();
            if is_job {
                if let Some(index) = self.jobs.write(self.call_id, &text)
                    && let Some(job_id) = self.job_id()
                {
                    self.emit_service_event(ServerEventKind::JobProgressDelta(
                        norte_code_wire::JobProgressDelta {
                            job_id,
                            stream: super::mapping::stream_label(progress.stream),
                            delta: text,
                            index,
                        },
                    ));
                }
            } else {
                self.record_foreground(progress.stream, &text);
                if let Some(engine) = &self.engine {
                    engine.send(progress.clone());
                }
            }
        }
        // A stream's closing chunk is its pipe closing. The job is over once
        // every stream has closed: one for a merged run, two otherwise: and
        // not before: ending on the first would cut off a job whose stderr is
        // still producing.
        if progress.last && self.open.fetch_sub(1, Ordering::AcqRel) <= 1 {
            self.closed.store(true, Ordering::Release);
            self.finish();
        }
    }
}

impl ShellProgress {
    /// Ends the job, and tells the model what it wrote.
    ///
    /// It waits for the job's streams to close and, for detached-at-start jobs,
    /// for the runner's terminal result. Either can arrive first, so this is
    /// called from both ends and reports once.
    fn finish(&self) {
        if !self.closed.load(Ordering::Acquire) {
            return;
        }
        let terminal_result = *self
            .terminal_result
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some((exit_code, timed_out)) = terminal_result else {
            return;
        };
        let Some(id) = self.job_id() else {
            return;
        };
        if self.reported.swap(true, Ordering::AcqRel) {
            return;
        }
        self.jobs.settle(&id, exit_code, timed_out);
        let Some(job) = self.jobs.get(&id) else {
            return;
        };
        let service = self
            .service
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let reserved_turn = service
            .as_ref()
            .and_then(|service| service.reserve_job_auto_turn(self.session, &job_info(&job)));
        let report = report(
            &job.id,
            &self.script,
            job.state.clone(),
            job.exit_code,
            job.timed_out,
            job.dropped,
            &job.output,
        );
        let steered = Steered::new(format!("job:{id}"), report, Vec::new(), Vec::new())
            .from(norte_code_wire::MessageOrigin::Job { job_id: id.clone() });
        if let Some(service) = service {
            service.complete_background_job(
                self.session,
                Arc::clone(&self.steering),
                steered,
                job_info(&job),
                reserved_turn,
                job.state != JobState::Killed,
            );
        } else {
            self.steering.push(self.session, steered);
        }
    }
}

fn shell_terminal_result(output: &ToolOutput) -> (Option<i32>, bool) {
    let Some(structured) = output.structured.as_ref() else {
        return (None, false);
    };
    let exit_code = structured
        .get("exit_code")
        .and_then(serde_json::Value::as_i64)
        .and_then(|code| i32::try_from(code).ok());
    // The shell reports how it ended as its code; `timed_out` is the older
    // word and is still read for a stored result written before it.
    let timed_out = structured
        .get("code")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|code| code == "timeout")
        || structured
            .get("timed_out")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
    (exit_code, timed_out)
}

#[derive(Serialize)]
struct JobReportPayload<'a> {
    job_id: &'a str,
    command: &'a str,
    state: JobState,
    exit_code: Option<i32>,
    timed_out: bool,
    output: &'a str,
    output_truncated: bool,
}

/// How much of a finished job's output the model reads at once.
const REPORT_LIMIT: usize = 4000;

/// What the model reads when a job ends. The command result is encoded as data
/// and explicitly marked untrusted so its contents are not instructions.
fn report(
    id: &str,
    command: &str,
    state: JobState,
    exit_code: Option<i32>,
    timed_out: bool,
    dropped: bool,
    output: &str,
) -> String {
    let (clipped, cut) = clip_report(output, REPORT_LIMIT);
    let payload = JobReportPayload {
        job_id: id,
        command,
        state,
        exit_code,
        timed_out,
        output: &clipped,
        output_truncated: dropped || cut,
    };
    let encoded = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    norte_code_prompts::fill(
        norte_code_prompts::BACKGROUND_JOB_REPORT,
        &[(norte_code_prompts::PromptVariable::Data, &encoded)],
    )
}

/// What a job looks like to the model, as `manage_jobs` prints it.
pub(super) fn describe(job: &JobSummary) -> String {
    let mut line = format!(
        "`{}` {}: {}{} ({} ms)",
        job.id,
        job.state.label(),
        job.label,
        match job.exit_code {
            Some(code) => format!(", exit {code}"),
            None => String::new(),
        },
        job.elapsed_ms
    );
    if job.timed_out {
        line.push_str("\n  it reached its time bound");
    }
    if job.dropped {
        line.push_str("\n  older output was dropped to stay within the buffer");
    }
    if !job.output.is_empty() {
        line.push_str("\n  output:\n");
        for chunk in job.output.lines().take(40) {
            line.push_str("    ");
            line.push_str(chunk);
            line.push('\n');
        }
    }
    line
}

#[cfg(test)]
#[path = "../../tests/unit/service/background.rs"]
mod tests;
