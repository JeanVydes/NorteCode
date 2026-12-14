//! Each open tab owns its own shared-client dialogue.
//! The UI owns its view workers, not a service lifecycle or an attachment lease.
use super::{
    ContentPart, ExecutionId, Message, MessageId, Observed, Projection, SessionId, SessionKey,
    Tree, UiModel, fold_ready, mount, ui,
};
use crate::{TuiError, app};
use futures_util::FutureExt;
use norte_code_client::prompt::{Binding, ExistingTextSession, PromptError};
use raep_net::Endpoint;
use std::{
    io::{self, IsTerminal},
    sync::OnceLock,
    time::Duration,
};
use tokio::{
    runtime::{Handle, RuntimeFlavor},
    sync::oneshot,
    task::{JoinError, JoinHandle},
};

mod directory;
mod history;
mod jobs;
mod tabs;

const READY: &str = "RAEP 2 · text prompts · Enter sends · Ctrl-Q exits";
pub(super) const UNKNOWN: &str = "Outcome unknown · reconcile before retrying · Ctrl-Q exits";
pub(super) const INVALID: &str = "Plain text only · 1–8192 bytes · Ctrl-Q exits";

// Terminal restoration and the signal watcher are process-wide. Never release
// this claim, even if entering the screen fails partway through.
static SCREEN: OnceLock<()> = OnceLock::new();

pub(super) fn claim_screen(screen: &OnceLock<()>) -> io::Result<()> {
    screen
        .set(())
        .map_err(|()| io::Error::other("terminal requires a fresh process"))
}

/// Show sequential text prompts and their settled answers on a RAEP 2 HTTP/SSE host.
///
/// Call from a multithreaded Tokio runtime with time and I/O enabled. The caller
/// supplies the private credential and exact existing session. No startup,
/// fallback, automatic resubmission or remote cancellation occurs here.
///
/// Use a dedicated process. Do not mix this with other TUI entry points.
/// Once terminal setup starts, even a failed attempt consumes the one entry.
///
/// # Errors
/// Rejects reentry, unsupported terminals, runtimes, endpoints and credentials before
/// opening the screen. Reports an interrupted submission as an unknown outcome.
pub async fn run_prompt(endpoint: Endpoint, session: SessionId) -> Result<(), TuiError> {
    if !matches!(
        Handle::try_current().map(|h| h.runtime_flavor()),
        Ok(RuntimeFlavor::MultiThread)
    ) {
        return Err(io::Error::other("terminal requires multithreaded Tokio").into());
    }
    validate_session(&session)?;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("interactive terminal required").into());
    }
    let preferences = crate::config::ClientConfig::load()
        .map_err(|_| io::Error::other("invalid interface preferences"))?;
    claim_screen(&SCREEN)?;
    let target = SessionKey::new(session.as_str());
    let (mut directory, commands) = directory::Directory::new(endpoint);
    let mut tabs = tabs::Tabs::default();
    #[cfg(test)]
    let started = std::time::Instant::now();
    let screen = tokio::task::block_in_place(|| {
        app::run_with(
            |model| {
                model.focus_session(&target);
                model.session_mut().prompt_status = Some(history::LOADING);
                app::preferences(model, &preferences);
                (Some(preferences), Some(commands), None)
            },
            |model, tree| {
                #[cfg(test)]
                if started.elapsed() >= Duration::from_secs(20) {
                    return Err(io::Error::other("PTY deadline exceeded"));
                }
                let changed = directory.fold(model, tree, &mut tabs);
                Ok(tabs.fold(model, tree, &directory.endpoint)? || changed)
            },
        )
    });
    drop(directory);
    let result = tabs.close().await;
    screen?;
    result.map_err(|reason| io::Error::other(reason).into())
}

pub(super) fn validate_session(session: &SessionId) -> io::Result<()> {
    let name = session.as_str();
    if name.trim().is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err(io::Error::other("invalid session identifier"));
    }
    Ok(())
}

// History and prompts borrow the same session, never a second cursor.
// Only network tasks take this lock; the terminal thread never waits for it.
type Dialogue = std::sync::Arc<tokio::sync::Mutex<ExistingTextSession>>;
type Reply = Result<Option<(Dialogue, Observed<Message>)>, PromptError>;
struct Worker(JoinHandle<Reply>);

impl Drop for Worker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

// Dropping a tab, receipt or terminal is not a cancellation request.
async fn cancel_signal(receiver: oneshot::Receiver<()>) {
    if receiver.await.is_err() {
        std::future::pending::<()>().await;
    }
}

fn start(
    model: &mut UiModel,
    tree: &Tree,
    client: Dialogue,
    id: &SessionId,
    prior: usize,
) -> io::Result<Worker> {
    let apply = mount(model, tree, id, prior)
        .ok_or_else(|| io::Error::other("cannot mount the prompt session"))?;
    let Some(Projection::Waiting { input, cancel, .. }) = &mut model.session_mut().projection
    else {
        return Err(io::Error::other("missing prompt mount"));
    };
    let (submit, prompt) = oneshot::channel();
    *input = Some(submit);
    let (stop, signal) = oneshot::channel();
    *cancel = Some(stop);
    Ok(Worker(tokio::spawn(async move {
        let Ok(text) = prompt.await else {
            return Ok(None); // The user quit without submitting anything.
        };
        let answer = client
            .lock()
            .await
            .send_cancellable_with_application(&text, apply, cancel_signal(signal))
            .await?;
        Ok(Some((client, answer)))
    })))
}

type Outcome = Result<(), &'static str>;

#[derive(Default)]
struct Run {
    history: history::Reader,
    jobs: jobs::Read,
    worker: Option<Worker>,
    completed: usize,
    stored: Option<(ExecutionId, MessageId, String)>,
    outcome: Option<Outcome>,
}

impl Run {
    fn fold(
        &mut self,
        model: &mut UiModel,
        tree: &mut Tree,
        target: &SessionKey,
        id: &SessionId,
    ) -> io::Result<bool> {
        if model.registry.focused() != Some(target) || model.session().key.as_ref() != Some(target)
        {
            return Err(io::Error::other("prompt session changed"));
        }
        let mut refreshed = self.history.fold(model, tree, self.outcome.is_some());
        refreshed |= self.jobs.fold(model);
        if self.outcome.is_some() {
            return Ok(refreshed);
        }
        fold_ready(model, tree, target);
        let mut dirty = refreshed;
        if self.stored.is_none()
            && let Some(Projection::Applied { execution, message }) = &model.session().projection
        {
            let rows = tree
                .find::<ui::Transcript>("stream")
                .map(ui::Transcript::items);
            let Some(ui::Item::Assistant { text, turn: None }) =
                rows.and_then(|items| items.last())
            else {
                return Err(io::Error::other("missing settled response"));
            };
            self.stored = Some((execution.clone(), message.clone(), text.clone()));
            dirty = true;
        }
        if let Some(worker) = &mut self.worker
            && let Some(result) = (&mut worker.0).now_or_never()
        {
            self.worker = None;
            let outcome = self.check(result);
            let status = match outcome {
                Err(reason) => {
                    self.outcome = Some(Err(reason));
                    reason
                }
                Ok(Some(client)) => self.complete(model, tree, client, id)?,
                Ok(None) => return Err(io::Error::other("prompt input lost")),
            };
            model.session_mut().prompt_status = Some(status);
            dirty = true;
        }
        Ok(dirty)
    }

    // Only a successful shared-client exchange, never a local draw, enables
    // another user submission. No fallback or automatic resubmission.
    fn complete(
        &mut self,
        model: &mut UiModel,
        tree: &Tree,
        client: Dialogue,
        id: &SessionId,
    ) -> io::Result<&'static str> {
        self.stored = None;

        let stream = tree
            .find::<ui::Transcript>("stream")
            .ok_or_else(|| io::Error::other("missing transcript"))?;
        self.completed = stream.items().len();
        if stream.can_append_without_trim() {
            self.worker = Some(start(model, tree, client, id, self.completed)?);
            Ok("Answer complete · Enter sends · Ctrl-Q exits")
        } else {
            self.outcome = Some(Ok(()));
            Ok("Transcript full · Ctrl-Q exits")
        }
    }

    fn check(&self, result: Result<Reply, JoinError>) -> Result<Option<Dialogue>, &'static str> {
        let (client, answer) = match result {
            Ok(Ok(Some(reply))) => reply,
            Ok(Ok(None)) if self.stored.is_none() => return Ok(None),
            Ok(Err(PromptError::Input)) => return Err(INVALID),
            Ok(Err(PromptError::Attach)) => return Err("Could not attach · Ctrl-Q exits"),
            Ok(Err(PromptError::Rejected(raep_types_v2::ErrorCode::Standard(
                raep_types_v2::StandardErrorCode::ReplayUnavailable,
            )))) => return Err("Replay no longer retained · no prompt sent · Ctrl-Q exits"),
            Ok(Err(PromptError::Rejected(_))) => return Err("Prompt rejected · Ctrl-Q exits"),
            Ok(Err(PromptError::Failed(_))) => return Err("Execution failed · Ctrl-Q exits"),
            Ok(Err(PromptError::Cancelled)) => return Err("Execution cancelled · Ctrl-Q exits"),
            _ => return Err(UNKNOWN),
        };
        let Some((execution, message, text)) = &self.stored else {
            return Err(UNKNOWN);
        };
        let mut remaining = text.as_str();
        for part in answer.value.content.as_slice() {
            let ContentPart::Text(fragment) = part else {
                return Err(UNKNOWN);
            };
            remaining = remaining.strip_prefix(fragment.as_str()).ok_or(UNKNOWN)?;
        }
        if execution != &answer.execution || message != &answer.value.id || !remaining.is_empty() {
            return Err(UNKNOWN);
        }
        Ok(Some(client))
    }

    async fn close(mut self) -> Outcome {
        let Some(mut worker) = self.worker.take() else {
            return self.outcome.unwrap_or(Ok(()));
        };
        // run_with has already restored the terminal and dropped the input slot.
        if let Ok(result) = tokio::time::timeout(Duration::from_secs(2), &mut worker.0).await {
            self.check(result).map(|_| ())
        } else {
            worker.0.abort();
            let _ = (&mut worker.0).await;
            Err(UNKNOWN)
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/settled_projection/dialogue.rs"]
mod dialogue;
