//! Sequential text prompts on an already provisioned local session.
//! The UI owns a single worker, not a service lifecycle or an attachment lease.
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
    net::SocketAddr,
    sync::OnceLock,
    time::Duration,
};
use tokio::{
    runtime::{Handle, RuntimeFlavor},
    sync::oneshot,
    task::{JoinError, JoinHandle},
};

const READY: &str = "RAEP 2 local · text prompts · Enter sends · Ctrl-Q exits";
pub(super) const UNKNOWN: &str = "Outcome unknown · reconcile before retrying · Ctrl-Q exits";
pub(super) const INVALID: &str = "Plain text only · 1–8192 bytes · no commands · Ctrl-Q exits";

// Terminal restoration and the signal watcher are process-wide. Never release
// this claim, even if entering the screen fails partway through.
static LOCAL_SCREEN: OnceLock<()> = OnceLock::new();

pub(super) fn claim_screen(screen: &OnceLock<()>) -> io::Result<()> {
    screen
        .set(())
        .map_err(|()| io::Error::other("local prompt requires a fresh process"))
}

/// Show sequential text prompts and their settled answers on a local HTTP/SSE host.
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
pub async fn run_local_prompt(
    address: SocketAddr,
    bearer: &str,
    session: SessionId,
) -> Result<(), TuiError> {
    if !matches!(
        Handle::try_current().map(|h| h.runtime_flavor()),
        Ok(RuntimeFlavor::MultiThread)
    ) {
        return Err(io::Error::other("local prompt requires multithreaded Tokio").into());
    }
    let endpoint = endpoint(address, bearer, &session)?;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("local prompt requires a terminal").into());
    }
    claim_screen(&LOCAL_SCREEN)?;
    let target = SessionKey::new(session.as_str());
    let mut setup = Some(ExistingTextSession::new(
        endpoint,
        Binding::HttpSse,
        session.clone(),
    ));
    let mut run = Run::default();
    #[cfg(test)]
    let started = std::time::Instant::now();
    let screen = tokio::task::block_in_place(|| {
        app::run_with(
            &app::InputMode::Local(target.clone()),
            |model| {
                model.focus_session(&target);
                model.session_mut().local_status = Some(READY);
                (None, None, None)
            },
            |model, tree| {
                #[cfg(test)]
                if started.elapsed() >= Duration::from_secs(20) {
                    return Err(io::Error::other("PTY deadline exceeded"));
                }
                if let Some(client) = setup.take() {
                    run.worker = Some(start(model, tree, client, &session, 0)?);
                }
                run.fold(model, tree, &target, &session)
            },
        )
    });
    let result = run.close().await;
    screen?;
    result.map_err(|reason| io::Error::other(reason).into())
}

pub(super) fn endpoint(
    address: SocketAddr,
    bearer: &str,
    session: &SessionId,
) -> io::Result<Endpoint> {
    let name = session.as_str();
    if !address.ip().is_loopback()
        || address.port() == 0
        || matches!(address, SocketAddr::V6(v6) if v6.scope_id() != 0 || v6.flowinfo() != 0)
        || name.trim().is_empty()
        || name.trim() != name
        || name.chars().any(char::is_control)
    {
        return Err(io::Error::other("invalid local prompt destination"));
    }
    Endpoint::new(&format!("http://{address}"), bearer)
        .map_err(|_| io::Error::other("invalid local endpoint or credential"))
}

type Reply = Result<Option<(ExistingTextSession, Observed<Message>)>, PromptError>;
struct Worker(JoinHandle<Reply>);

impl Drop for Worker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn start(
    model: &mut UiModel,
    tree: &Tree,
    mut client: ExistingTextSession,
    id: &SessionId,
    prior: usize,
) -> io::Result<Worker> {
    let apply = mount(model, tree, id, prior)
        .ok_or_else(|| io::Error::other("cannot mount the prompt session"))?;
    let Some(Projection::Waiting { input, .. }) = &mut model.session_mut().projection else {
        return Err(io::Error::other("missing prompt mount"));
    };
    let (submit, prompt) = oneshot::channel();
    *input = Some(submit);
    Ok(Worker(tokio::spawn(async move {
        let Ok(text) = prompt.await else {
            return Ok(None); // The user quit without submitting anything.
        };
        let answer = client.send_with_application(&text, apply).await?;
        Ok(Some((client, answer)))
    })))
}

type Outcome = Result<(), &'static str>;

#[derive(Default)]
struct Run {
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
        if self.outcome.is_some() {
            return Ok(false);
        }
        fold_ready(model, tree, target);
        let mut dirty = false;
        if self.stored.is_none()
            && let Some(Projection::Applied { execution, message }) = &model.session().projection
        {
            let rows = tree
                .find::<ui::Transcript>("stream")
                .map(ui::Transcript::items);
            let Some(ui::Item::Assistant { text, turn: None }) =
                rows.and_then(|items| items.get(self.completed))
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
            model.session_mut().local_status = Some(status);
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
        client: ExistingTextSession,
        id: &SessionId,
    ) -> io::Result<&'static str> {
        self.stored = None;
        self.completed = self
            .completed
            .checked_add(1)
            .ok_or_else(|| io::Error::other("too many settled responses"))?;
        let stream = tree
            .find::<ui::Transcript>("stream")
            .ok_or_else(|| io::Error::other("missing transcript"))?;
        if stream.can_append_without_trim() {
            self.worker = Some(start(model, tree, client, id, self.completed)?);
            Ok("Answer complete · Enter sends · Ctrl-Q exits")
        } else {
            self.outcome = Some(Ok(()));
            Ok("Transcript full · Ctrl-Q exits")
        }
    }

    fn check(
        &self,
        result: Result<Reply, JoinError>,
    ) -> Result<Option<ExistingTextSession>, &'static str> {
        let (client, answer) = match result {
            Ok(Ok(Some(reply))) => reply,
            Ok(Ok(None)) if self.stored.is_none() => return Ok(None),
            Ok(Err(PromptError::Input)) => return Err(INVALID),
            Ok(Err(PromptError::Attach)) => return Err("Could not attach · Ctrl-Q exits"),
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
