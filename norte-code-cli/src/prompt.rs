//! One durable RAEP 2 prompt, with the settled answer on stdout.
//!
//! Errors go to stderr as one JSON object, so a caller reading stdout never
//! mistakes a failure for the model's answer.

use std::io::Write as _;

use norte_code_client::prompt::{
    Binding, DialogueCheckpoint, ExistingTextSession, PromptError, open_session,
};

mod configure;
#[cfg(test)]
mod review;

/// What the run prints.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The model's final message, as text.
    Answer,
    /// The conversation as JSON: every item the session recorded.
    Transcript,
    /// Every RAEP frame the session sends, as JSON.
    Raw,
}

/// How the run treats the session it uses.
#[derive(Clone, Default)]
pub struct Options {
    /// The same user profile that supplied the immutable endpoint.
    pub settings: Option<norte_code_config::CliConfig>,
    /// Explicit private local terminal consent; never enabled automatically.
    pub review_tools: bool,
    /// A full canonical definition or typed patch resolved by the host before creation.
    pub selection: Option<norte_code_config::AgentSelection>,
    /// Keep the session when the run ends; otherwise it is deleted.
    pub persists: bool,
    /// Send to this session instead of creating one.
    pub session_id: Option<String>,
    /// Print as the turn goes: tokens for the answer, one item per line for the
    /// transcript, one frame per line for the raw stream. Without it, the run
    /// prints the finished result once.
    pub stream: bool,
    /// Give up after this many seconds without an event.
    ///
    /// Absent uses the default; valid values are 1–3600.
    pub timeout_s: Option<u64>,
    /// The agent to run as. It picks the agent of a new session and must
    /// match the agent of an existing one.
    pub agent: Option<String>,
    /// The reasoning setting for this run: `auto`, `off`, an effort name, or
    /// `budget:<tokens>`.
    pub thinking: Option<String>,
    /// The provider to switch to, with `model`.
    pub provider: Option<String>,
    /// The model to switch to.
    pub model: Option<String>,
}

/// Seconds a run waits for a finished turn when the caller names none.
pub const DEFAULT_TIMEOUT_S: u64 = 300;

/// The machine name of a failure, stable for a reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The session runs another agent.
    AgentMismatch,
    /// The session could not be attached.
    Attach,
    /// The run was cancelled.
    Cancelled,
    /// The configuration is invalid.
    Configuration,
    /// The host may have accepted the input; do not automatically retry.
    OutcomeUnknown,
    /// The service no longer retains the requested prefix. No prompt was sent.
    ReplayUnavailable,
    /// The input was rejected.
    Rejected,
    /// The runtime failed.
    Runtime,
}

/// A failure, as the JSON stderr carries.
pub struct Failure {
    /// What went wrong, as a machine reads it.
    pub kind: FailureKind,
    /// What a person reads.
    pub message: String,
    /// The session the run was using, when it had one.
    pub session: Option<String>,
}

impl Failure {
    fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            session: None,
        }
    }

    fn of(mut self, session: &str) -> Self {
        self.session = Some(session.to_owned());
        self
    }

    /// The object as one line of JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string(&FailureLine {
            kind: self.kind,
            message: &self.message,
            session: self.session.as_deref(),
        })
        .unwrap_or_default()
    }
}

pub(super) fn run_prompt(
    prompt: &str,
    mode: Mode,
    options: &Options,
    mut endpoint: raep_net::Endpoint,
) -> Result<(), Failure> {
    if prompt.len() > 8 * 1024 || prompt.trim().is_empty() {
        return Err(failure(PromptError::Input));
    }
    if mode != Mode::Answer
        || options.stream
        || options.selection.is_some()
        || options.review_tools
        || options.provider.is_some()
        || options.model.is_some()
        || options.thinking.is_some()
        || (options.session_id.is_none() && !options.persists)
    {
        return Err(Failure::new(
            FailureKind::Configuration,
            "unsupported session options",
        ));
    }
    let seconds = options.timeout_s.unwrap_or(DEFAULT_TIMEOUT_S);
    endpoint = endpoint
        .with_limits(raep_net::Limits {
            io_timeout: std::time::Duration::from_secs(seconds),
            ..Default::default()
        })
        .map_err(|_| {
            Failure::new(
                FailureKind::Configuration,
                "RAEP frame timeout must be 1..3600 seconds",
            )
        })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Failure::new(FailureKind::Runtime, "could not start runtime"))?;
    runtime.block_on(async {
        let session = open_session(
            &endpoint,
            Binding::HttpSse,
            if options.session_id.is_none() {
                options.agent.as_deref()
            } else {
                None
            },
            options.session_id.as_deref(),
        )
        .await
        .map_err(|error| match error {
            PromptError::Input => Failure::new(
                FailureKind::Configuration,
                "invalid session or agent identifier",
            ),
            other => failure(other),
        })?;
        if options.session_id.is_none() {
            eprintln!("{}", serde_json::json!({"session":session.as_str()}));
        } else if let Some(agent) = options.agent.as_deref() {
            let expected = raep_types_v2::AgentId::new(agent).map_err(|_| {
                Failure::new(FailureKind::Configuration, "invalid agent identifier")
            })?;
            let visible = norte_code_client::prompt::discover(&endpoint, Binding::HttpSse)
                .await
                .map_err(failure)?;
            configure::require_agent(&visible.agents, &session, &expected)?;
        }
        // Discovery is an assertion, not authority. Always acquire the
        // controller through the shared client before the single Submit.
        let settings = options.settings.as_ref().ok_or_else(|| {
            Failure::new(FailureKind::Configuration, "missing checkpoint profile")
        })?;
        let mut checkpoint = crate::checkpoint::Checkpoint::open(settings, &session)
            .map_err(|e| Failure::new(FailureKind::Configuration, e).of(session.as_str()))?;
        let mut dialogue = ExistingTextSession::restore(
            endpoint,
            Binding::HttpSse,
            session.clone(),
            checkpoint.position(),
        );
        dialogue
            .send_checkpointed(prompt, &mut checkpoint, |answer| async move {
                let mut text = String::new();
                for part in answer.value.content.as_slice() {
                    let raep_types_v2::ContentPart::Text(fragment) = part else {
                        return false;
                    };
                    text.push_str(fragment);
                }
                let mut out = std::io::stdout().lock();
                writeln!(out, "{}", text.trim_end())
                    .and_then(|()| out.flush())
                    .is_ok()
            })
            .await
            .map(|_| ())
            .map_err(|error| failure(error).of(session.as_str()))
    })
}

impl DialogueCheckpoint for crate::checkpoint::Checkpoint {
    fn begin(&mut self) -> bool {
        Self::begin(self).is_ok()
    }
    fn save(&mut self, position: &raep_types_v2::StreamPosition) -> bool {
        Self::save(self, position).is_ok()
    }
}

fn failure(error: PromptError) -> Failure {
    let (kind, message) = match error {
        PromptError::Input => (
            FailureKind::Rejected,
            "expected nonblank text of at most 8 KiB",
        ),
        PromptError::Attach => (
            FailureKind::Attach,
            "could not attach to the existing session",
        ),
        PromptError::Rejected(raep_types_v2::ErrorCode::Standard(
            raep_types_v2::StandardErrorCode::ReplayUnavailable,
        )) => (
            FailureKind::ReplayUnavailable,
            "session replay unavailable; no prompt sent. Resume from the original client or start a new session",
        ),
        PromptError::Rejected(_) => (FailureKind::Rejected, "prompt rejected"),
        PromptError::OutcomeUnknown => (
            FailureKind::OutcomeUnknown,
            "prompt outcome unknown; reconcile before retrying",
        ),
        PromptError::Cancelled => (FailureKind::Cancelled, "execution cancelled"),
        PromptError::Failed(_) => (FailureKind::Runtime, "execution failed"),
    };
    Failure {
        kind,
        message: message.to_owned(),
        session: None,
    }
}

/// The one-line JSON a failure writes to stderr.
#[derive(serde::Serialize)]
struct FailureLine<'a> {
    kind: FailureKind,
    message: &'a str,
    session: Option<&'a str>,
}

#[cfg(test)]
#[path = "../tests/unit/prompt_delivery.rs"]
mod delivery_tests;
