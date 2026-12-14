//! Remote job state, policy, and output metadata.

use serde::{Deserialize, Serialize};

/// Durable status owned by Norte Code's background work ledger.
///
/// The serialized spellings are part of existing session records. They do not
/// identify a transport operation or authorize a job transition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JobState {
    /// Still executing.
    Running,
    /// Reached a successful terminal result.
    Completed,
    /// Reached an unsuccessful terminal result.
    Failed,
    /// Ended after a stop was applied.
    Killed,
    /// Reached its effective time limit.
    TimedOut,
}

/// Read the bounded live status of jobs on the authorized session.
pub const JOBS_LIST_OPERATION: &str = "norte.jobs.list";
/// Exact contract version of the status projection.
pub const JOBS_LIST_VERSION: &str = "1";

/// Count bound for the session job status projection.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionJobsRequest {
    /// Maximum number of job statuses to return.
    #[schemars(range(min = 1, max = 100))]
    pub limit: u16,
}

/// A status only, without arguments, labels or output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionJobStatus {
    /// Stable identifier from the host's existing job registry.
    pub id: String,
    /// Current host state of this job.
    pub state: JobState,
}

/// A bounded snapshot from one authorized session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionJobs {
    /// Statuses in logical identifier order.
    pub jobs: Vec<SessionJobStatus>,
    /// The result is incomplete because the item limit was reached.
    pub has_more: bool,
}

/// The state a payload without one reads as: a job that just started.
#[must_use]
pub fn job_state_running() -> JobState {
    JobState::Running
}

/// The readings and spellings a job state needs beyond its variants.
pub trait JobStateExt {
    /// Whether the job is still doing work.
    fn is_running(&self) -> bool;
    /// Whether the job is over.
    fn is_done(&self) -> bool;
    /// The word a person and the model read.
    fn label(&self) -> &'static str;
}

impl JobStateExt for JobState {
    fn is_running(&self) -> bool {
        *self == Self::Running
    }

    fn is_done(&self) -> bool {
        !self.is_running()
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Killed => "stopped",
            Self::TimedOut => "timed out",
        }
    }
}

/// Effective limits applied to a detached job.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobLimits {
    /// Runtime ceiling in seconds, when the runner is bounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u64>,
    /// Maximum captured output in bytes, when the runner has an output cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_bytes: Option<u64>,
}

/// When the result of a detached job is offered to the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobTurnPolicy {
    /// Start a turn for every terminal job result.
    Always,
    /// Start a turn only for failed, killed, or timed-out jobs.
    OnFailure,
    /// Record the result for the next user turn without starting one.
    #[default]
    Never,
}

/// One background job, as a client sees it.
///
/// It is the registry's summary, flattened for the wire: the output is a string
/// rather than a byte buffer, the state is the word the model reads, and the
/// timings are milliseconds. A client that only lists jobs ignores the output;
/// one that checks a job reads it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobInfo {
    /// The id the model was given.
    #[serde(default)]
    pub id: String,
    /// The tool call that started it, when a call did.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool_call_id: String,
    /// Unix timestamp in milliseconds when it started.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub started_at: u64,
    /// The runtime and output bounds it was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<JobLimits>,
    /// The label, clipped to one line: a shell's script, a subagent's title.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Where it stands.
    #[serde(default = "job_state_running")]
    pub state: JobState,
    /// The exit code, once it ended on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Whether its time bound killed it.
    #[serde(default)]
    pub timed_out: bool,
    /// Milliseconds since it started.
    #[serde(default)]
    pub elapsed_ms: u64,
    /// The most recent output.
    #[serde(default)]
    pub output: String,
    /// Whether older output was dropped to stay within the buffer.
    #[serde(default)]
    pub dropped: bool,
    /// Total output bytes written, including bytes no longer retained.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub output_bytes_total: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}
