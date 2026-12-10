//! One prompt, no interface: print the answer, the transcript or the raw frames.
//!
//! Errors go to stderr as one JSON object, so a caller reading stdout never
//! mistakes a failure for the model's answer.

use std::io::Write as _;

use futures_util::StreamExt as _;

use norte_code_client::{AgentClient as _, RestClient};
use norte_code_wire::{ServerEventKind, SessionKey};

use crate::service;
mod configure;
pub(super) mod review;
use configure::configure;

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
    /// Absent uses the default; `0` waits as long as it takes.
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
    /// The model cannot do what was asked.
    ModelIncompatible,
    /// No turn was running.
    NoTurn,
    /// The input was rejected.
    Rejected,
    /// The runtime failed.
    Runtime,
    /// The service failed.
    Service,
    /// The session does not exist.
    SessionNotFound,
    /// The turn was stopped.
    Stopped,
    /// The event stream failed.
    Stream,
    /// The event stream ended early.
    StreamClosed,
    /// The run timed out.
    Timeout,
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

/// Sends one prompt to a session and prints the result.
pub fn run(prompt: &str, mode: Mode, options: &Options) -> Result<(), Failure> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            Failure::new(
                FailureKind::Runtime,
                format!("could not start the runtime: {error}"),
            )
        })?;
    runtime.block_on(run_prompt(prompt, mode, options))
}

async fn run_prompt(prompt: &str, mode: Mode, options: &Options) -> Result<(), Failure> {
    let url = service::service_url();
    let token = service::service_auth();
    let api = RestClient::new(&url, &token)
        .map_err(|error| Failure::new(FailureKind::Configuration, error.to_string()))?;
    let (summary, created) = match options.session_id.as_deref() {
        Some(id) => (
            api.sessions()
                .await
                .map_err(|error| {
                    Failure::new(
                        FailureKind::Service,
                        format!("could not list the sessions: {error}"),
                    )
                })?
                .into_iter()
                .find(|session| session.session_id == id)
                .ok_or_else(|| {
                    Failure::new(FailureKind::SessionNotFound, format!("no session `{id}`"))
                })?,
            false,
        ),
        None => (
            {
                let default_agent = service::agent_id();
                let agent = options.agent.as_deref().unwrap_or(&default_agent);
                if let Some(selection) = &options.selection {
                    api.create_defined_session(&norte_code_wire::overrides::DefinedSessionRequest {
                        agent_id: options.agent.clone(),
                        agent_selection: selection,
                        title: None,
                        provider: options.provider.clone(),
                        model: options.model.clone(),
                    })
                    .await
                } else {
                    api.create_session(agent, None, None).await
                }
            }
            .map_err(|error| {
                Failure::new(
                    FailureKind::Service,
                    format!("could not create a session: {error}"),
                )
            })?,
            true,
        ),
    };
    let session = summary.session_id.clone();
    let current = summary.agent.as_ref().map(|agent| agent.id.clone());
    if let (Some(requested), Some(current)) = (options.agent.as_deref(), current.as_deref())
        && requested != current
        && !created
    {
        return Err(Failure::new(
            FailureKind::AgentMismatch,
            format!("the session runs agent `{current}`, not `{requested}`"),
        )
        .of(&session));
    }
    // The agent that owns the session is what the stream and the attach
    // address, whatever `cli.json` says: a session of `explorer` is not
    // reached by attaching as the default agent.
    let agent = current
        .clone()
        .or_else(|| options.agent.clone())
        .unwrap_or_else(service::agent_id);
    let outcome = converse(
        &api,
        &agent,
        &session,
        summary.provider.as_deref(),
        summary.model.as_ref().map(|model| model.id.as_str()),
        prompt,
        mode,
        options,
    )
    .await;
    // What the run prints comes before the cleanup: deleting the session first
    // makes a later read of its transcript fail.
    let printed = match &outcome {
        Ok(()) => Ok(()),
        Err(failure) => Err(Failure {
            session: failure.session.clone().or_else(|| Some(session.clone())),
            ..Failure::new(failure.kind, failure.message.clone())
        }),
    };
    // A cancelled run leaves nothing behind, even with `--persists`: the
    // session was interrupted, not used.
    let cancelled = matches!(&outcome, Err(failure) if failure.kind == FailureKind::Cancelled);
    if created
        && (!options.persists || cancelled)
        && let Err(error) = api.delete_session(&session).await
    {
        let cleanup = format!("could not delete temporary session `{session}`: {error}");
        return match printed {
            Ok(()) => Err(Failure::new(FailureKind::Service, cleanup).of(&session)),
            Err(mut failure) => {
                failure.message = format!("{}; {cleanup}", failure.message);
                Err(failure)
            }
        };
    }
    printed
}

/// The session's history as JSON.

async fn converse(
    api: &RestClient,
    agent: &str,
    session: &str,
    provider: Option<&str>,
    model: Option<&str>,
    prompt: &str,
    mode: Mode,
    options: &Options,
) -> Result<(), Failure> {
    let client = api
        .streaming_companion(session, agent)
        .map_err(|error| Failure::new(FailureKind::Configuration, error.to_string()))?;
    let (mut stream, review) = if options.review_tools {
        let (stream, controller) = client.open_review_controller(session).await.map_err(|_| {
            Failure::new(
                FailureKind::Attach,
                "private authenticated controller was not granted",
            )
        })?;
        (stream, Some(controller))
    } else {
        api.attach(session, agent).await.map_err(|error| {
            Failure::new(
                FailureKind::Attach,
                format!("could not attach to the session: {error}"),
            )
        })?;
        let stream = client.open_events(session).await.map_err(|error| {
            Failure::new(
                FailureKind::Stream,
                format!("could not open the session stream: {error}"),
            )
        })?;
        (stream, None)
    };
    configure(api, session, provider, model, options).await?;
    let reviewer = review::drive(review);
    tokio::pin!(reviewer);
    let timeout_s = match options.timeout_s {
        None => Some(DEFAULT_TIMEOUT_S),
        Some(0) => None,
        Some(seconds) => Some(seconds),
    };
    let mut printer = Printer::new(options, mode);
    // What the session already held is part of the transcript, and it is read
    // before the run while the session is still there. A new session holds
    // nothing but its system prompt, which the history leaves out.
    if mode == Mode::Transcript && options.session_id.is_some() {
        match api.history(session).await {
            Ok(history) => printer.seed(history),
            Err(error) => printer.note(&format!("could not read the history: {error}")),
        }
    }
    // Ctrl-C and SIGTERM ask the host to cancel the turn, then end the run.
    let mut interrupt = Box::pin(async {
        #[cfg(unix)]
        let mut term =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(signal) => Some(signal),
                Err(_) => None,
            };
        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                let _ = result;
            }
            _ = async {
                #[cfg(unix)]
                if let Some(term) = term.as_mut() {
                    term.recv().await;
                }
                #[cfg(not(unix))]
                std::future::pending::<()>().await;
            } => {}
        }
    });
    let budget = timeout_s.map(std::time::Duration::from_secs);
    let mut last_event = std::time::Instant::now();
    let key = SessionKey::new(session.to_owned());
    let mut turn: Option<String> = None;
    let mut sent = false;
    loop {
        // The clock restarts on every event: a turn that keeps reporting is
        // alive, and only a silent one runs out. This is how a turn that never
        // ends is cut short without waiting the whole timeout from the start.
        let left = budget.map(|limit| limit.saturating_sub(last_event.elapsed()));
        let next = tokio::select! {
            e = &mut reviewer => return Err(Failure::new(FailureKind::Rejected,e)),
            () = &mut interrupt => {
                printer.flush();
                if let Some(turn) = turn.as_deref()
                    && let Ok(id) = norte_code_client::TurnId::new(turn.to_owned())
                {
                    let _ = api.cancel_turn(session, &id).await;
                }
                return Err(Failure::new(FailureKind::Cancelled, "interrupted by the user"));
            }
            // The timeout wraps the read itself, so a stream that sends
            // nothing at all still runs out.
            next = async { match left {
                Some(left) => match tokio::time::timeout(left, stream.next()).await {
                    Ok(next) => Ok(next),
                    Err(_) => Err(()),
                },
                None => Ok(stream.next().await),
            } } => match next {
                Ok(next) => next,
                Err(()) => {
                    printer.flush();
                    let seconds = timeout_s.unwrap_or_default();
                    return Err(Failure::new(FailureKind::Timeout,
                        format!("the turn was silent for {seconds}s; the session is {session}"),
                    ));
                }
            },
        };
        last_event = std::time::Instant::now();
        let Some(event) = next else {
            printer.flush();
            return Err(Failure::new(
                FailureKind::StreamClosed,
                "the session stream closed before the turn finished",
            ));
        };
        printer.frame(&event);
        if event.session.as_ref() != Some(&key) {
            continue;
        }
        match &event.kind {
            ServerEventKind::InputAccepted(accepted) => turn = Some(accepted.turn_id.clone()),
            ServerEventKind::TurnStarted(started) => turn = Some(started.turn.to_string()),
            ServerEventKind::TurnActive(info) => turn = Some(info.turn.turn_id.clone()),
            ServerEventKind::TurnPhase(_) => {}
            ServerEventKind::TurnFinished(_) => {
                printer.flush();
                break;
            }
            ServerEventKind::TurnStopped(stopped) => {
                printer.flush();
                if stopped.reason == norte_code_wire::TURN_CANCELLED_REASON {
                    return Err(Failure::new(
                        FailureKind::Cancelled,
                        "the turn was cancelled",
                    ));
                }
                return Err(Failure::new(
                    FailureKind::Stopped,
                    format!("the turn stopped: {}", stopped.reason),
                ));
            }
            ServerEventKind::Error(error) => {
                printer.flush();
                return Err(Failure::new(
                    FailureKind::Service,
                    format!("{}: {}", error.code, error.message),
                ));
            }
            ServerEventKind::ReasoningDowngraded(downgraded) => {
                printer.flush();
                return Err(Failure::new(
                    FailureKind::ModelIncompatible,
                    downgraded.reason.clone(),
                ));
            }
            _ => {}
        }
        printer.item(&event.kind);
        if !sent {
            // A headless run ends with this turn, so nothing would read a
            // detached job's result: the instruction keeps the model from
            // starting one.
            let text = format!(
                "{prompt}\n\nThis run is headless: nobody will read a detached job's result, and no subagent can be managed after it. Do not call any subagent tool (spawn_agent, message_agent, wait_agent, inspect_agent, list_agents, stop_agent, delete_agent, ask_delegator) and do not set `detach: true` on any tool call. Do the work yourself and wait for it."
            );
            api.send_prompt(session, Some(&text), None, None, "queue")
                .await
                .map_err(|error| {
                    Failure::new(
                        FailureKind::Rejected,
                        format!("the message was rejected: {error}"),
                    )
                })?;
            sent = true;
        }
    }
    if turn.is_none() {
        // The stream said nothing about a turn, so there is no answer to print.
        return Err(Failure::new(
            FailureKind::NoTurn,
            "the session accepted the message but reported no turn",
        ));
    }
    printer.finish().await
}

/// The transcript name of a history item.
fn history_kind(kind: norte_code_wire::HistoryItemKind) -> &'static str {
    use norte_code_wire::HistoryItemKind;
    match kind {
        HistoryItemKind::User => "user",
        HistoryItemKind::Assistant => "assistant",
        HistoryItemKind::Tool => "tool",
        HistoryItemKind::SystemEvent => "system",
        HistoryItemKind::Reasoning => "reasoning",
        HistoryItemKind::ToolCall => "tool_call",
        HistoryItemKind::ToolResult => "tool_result",
        HistoryItemKind::Refusal => "refusal",
    }
}

/// What the run prints as events arrive.
///
/// Streaming is what each mode does with one event: the answer appends its
/// text, the transcript prints one item per event, and the raw mode prints the
/// frame itself. Without streaming the printer keeps the result and the caller
/// prints it once at the end.
struct Printer<'a> {
    options: &'a Options,
    mode: Mode,
    /// The assistant text seen so far.
    answer: String,
    /// Text waiting to be printed as one transcript item.
    pending: String,
    /// What `pending` is: `assistant`, `reasoning`.
    pending_kind: &'static str,
    /// Every item, in order, for the transcript mode.
    items: Vec<serde_json::Value>,
}

impl<'a> Printer<'a> {
    fn new(options: &'a Options, mode: Mode) -> Self {
        Self {
            options,
            mode,
            answer: String::new(),
            pending: String::new(),
            pending_kind: "assistant",
            items: Vec::new(),
        }
    }

    /// Starts the transcript with what was on the session before this run.
    fn seed(&mut self, history: Vec<norte_code_wire::HistoryItem>) {
        for item in history {
            self.line(
                serde_json::to_value(TranscriptLine::Message {
                    role: item.role,
                    text: &item.content,
                    message_kind: history_kind(item.kind),
                })
                .unwrap_or_default(),
            );
        }
    }

    /// Handles one frame before it is classified.
    fn frame(&mut self, event: &norte_code_wire::ServerEvent) {
        if self.mode == Mode::Raw {
            println!("{}", serde_json::to_string(event).unwrap_or_default());
        }
    }

    /// Records a diagnostic as a transcript item.
    fn note(&mut self, message: &str) {
        self.line(
            serde_json::to_value(TranscriptLine::Notice { text: message }).unwrap_or_default(),
        );
    }

    /// Folds one event into what is printed.
    fn item(&mut self, kind: &ServerEventKind) {
        match kind {
            ServerEventKind::Delta(delta) => match &delta.delta {
                norte_code_wire::Delta::Text { text, .. } => {
                    if self.pending_kind != "assistant" {
                        self.flush();
                    }
                    self.pending_kind = "assistant";
                    if self.mode == Mode::Answer && self.options.stream {
                        print!("{text}");
                        let _ = std::io::stdout().flush();
                    }
                    self.answer.push_str(text);
                    self.pending.push_str(text);
                }
                norte_code_wire::Delta::Reasoning { text, .. } => {
                    if self.pending_kind != "reasoning" {
                        self.flush();
                    }
                    self.pending_kind = "reasoning";
                    self.pending.push_str(text);
                }
                _ => {}
            },
            ServerEventKind::ToolStarted(started) => {
                self.flush();
                self.line(
                    serde_json::to_value(TranscriptLine::ToolCall {
                        tool: &started.tool,
                        call_id: &started.call_id,
                        arguments: started.arguments.as_ref(),
                    })
                    .unwrap_or_default(),
                );
            }
            ServerEventKind::ToolFinished(finished) => {
                self.flush();
                self.line(
                    serde_json::to_value(TranscriptLine::ToolResult {
                        tool: &finished.tool,
                        call_id: &finished.call_id,
                        is_error: finished.is_error,
                        detached: finished.detached,
                        truncated: finished.truncated,
                        output: finished.output.as_deref(),
                        error: finished.error.as_deref(),
                    })
                    .unwrap_or_default(),
                );
            }
            _ => {}
        }
    }

    /// Prints the text gathered so far as one transcript item.
    ///
    /// While streaming, each delta is its own item, because the point of
    /// streaming is to see them as they arrive. Otherwise the deltas of one
    /// kind are joined into a single item.
    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.pending);
        let kind = self.pending_kind;
        if self.options.stream {
            for piece in text.split_inclusive('\n') {
                self.line(
                    serde_json::to_value(TranscriptLine::Text {
                        text_kind: kind,
                        text: piece,
                    })
                    .unwrap_or_default(),
                );
            }
        } else {
            self.line(
                serde_json::to_value(TranscriptLine::Text {
                    text_kind: kind,
                    text: &text,
                })
                .unwrap_or_default(),
            );
        }
        self.pending_kind = "assistant";
    }

    /// Records one transcript item, and prints it when streaming.
    fn line(&mut self, value: serde_json::Value) {
        if self.mode != Mode::Transcript {
            return;
        }
        if self.options.stream {
            println!("{value}");
        }
        self.items.push(value);
    }

    /// Prints the finished result.
    async fn finish(mut self) -> Result<(), Failure> {
        self.flush();
        match self.mode {
            Mode::Answer => {
                if self.options.stream {
                    println!();
                } else {
                    println!("{}", self.answer.trim_end());
                }
            }
            // The transcript is what the stream carried; the session is
            // gone by the time the turn ends, so it cannot be read back.
            Mode::Transcript => {
                if !self.options.stream {
                    for item in &self.items {
                        println!("{item}");
                    }
                }
            }
            Mode::Raw => {}
        }
        Ok(())
    }
}

/// The one-line JSON a failure writes to stderr.
#[derive(serde::Serialize)]
struct FailureLine<'a> {
    kind: FailureKind,
    message: &'a str,
    session: Option<&'a str>,
}

/// One item of the transcript, tagged by what it is.
///
/// A reader consumes these lines as a stream, so the tag is the first thing it
/// can decide on, and every field is named rather than positional.
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TranscriptLine<'a> {
    /// A message the session already held.
    Message {
        role: norte_code_wire::MessageRole,
        text: &'a str,
        message_kind: &'a str,
    },
    /// A diagnostic, not part of the conversation.
    Notice { text: &'a str },
    /// Text the model produced, streamed or joined.
    Text { text_kind: &'a str, text: &'a str },
    ToolCall {
        tool: &'a str,
        call_id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        arguments: Option<&'a serde_json::Value>,
    },
    /// What the call answered.
    ToolResult {
        tool: &'a str,
        call_id: &'a str,
        is_error: bool,
        detached: bool,
        truncated: bool,
        output: Option<&'a str>,
        error: Option<&'a str>,
    },
}
