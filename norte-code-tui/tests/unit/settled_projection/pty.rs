//! Opt-in PTY subprocess fixture. It owns no daemon or legacy connection.
//! Its caller provisions the session and observes the HTTP/SSE wire.
use super::{
    ContentPart, Projection, SessionId, SessionKey, SessionScopedState, Tree, fold_ready, mount,
    rows, ui,
};
use norte_code_client::prompt::{Binding, existing_text_at_with_application};
use norte_code_config::PromptProtocol;
use raep_net::Endpoint;
use std::{
    fs,
    io::{self, IsTerminal},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

impl SessionScopedState {
    pub(crate) fn has_projection(&self) -> bool {
        self.projection.is_some()
    }

    // Only the original mount owns this sender. No prompt can be resubmitted
    // after a second Enter, a failed exchange or loss of the worker.
    pub(crate) fn offer_text(&mut self, tree: &mut Tree, text: &str) {
        let Some(Projection::Waiting { input, .. }) = self.projection.as_mut() else {
            return;
        };
        let Some(composer) = tree.find_mut::<ui::Composer>("composer") else {
            return;
        };
        if !text.trim().is_empty()
            && !text.trim_start().starts_with('/')
            && composer.draft().spans().is_empty()
            && let Some(sender) = input.take()
            && sender.send(text.to_owned()).is_ok()
        {
            composer.clear();
        }
    }
}

fn private_file(path: &Path) -> io::Result<String> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.len() > 16_384 {
        return Err(io::Error::other("expected a private PTY fixture file"));
    }
    fs::read_to_string(path)
}

#[derive(serde::Deserialize)]
struct Settings {
    #[serde(deserialize_with = "PromptProtocol::from_string")]
    prompt_protocol: PromptProtocol,
    service_url: String,
    service_auth: String,
}

fn fixture() -> io::Result<(Endpoint, SessionId)> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("missing fixture HOME"))?;
    let config = home.join("config");
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || !home.is_absolute()
        || std::env::current_dir()? != home.join("work")
        || std::env::var_os("XDG_CONFIG_HOME").as_deref() != Some(config.as_os_str())
        || home.symlink_metadata()?.permissions().mode() & 0o077 != 0
    {
        return Err(io::Error::other("expected an isolated terminal fixture"));
    }
    let root = config.join("norte-code");
    let id = private_file(&root.join("session"))?;
    if id.chars().any(char::is_control) {
        return Err(io::Error::other("unexpected control in fixture session"));
    }
    let session = SessionId::new(id).map_err(io::Error::other)?;
    let settings: Settings = serde_json::from_str(&private_file(&root.join("cli.json"))?)
        .map_err(|_| io::Error::other("invalid fixture settings"))?;
    if settings.prompt_protocol != PromptProtocol::Raep2HttpSseLocal
        || settings
            .service_url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|port| port.parse::<std::num::NonZeroU16>().ok())
            .is_none()
    {
        return Err(io::Error::other("expected the HTTP/SSE loopback fixture"));
    }
    let endpoint = Endpoint::new(&settings.service_url, &settings.service_auth)
        .map_err(|_| io::Error::other("invalid fixture endpoint"))?;
    Ok((endpoint, session))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the private loopback host and a controlling PTY"]
async fn real_prompt_loop() -> io::Result<()> {
    let (endpoint, session) = fixture()?;
    let target = SessionKey::new(session.as_str());
    let mut setup = Some((endpoint, session));
    let mut worker = None;
    let mut stored = None;
    let started = Instant::now();
    crate::app::run_with(
        |model| {
            model.focus_session(&target);
            (None, None, None)
        },
        |model, tree| {
            if started.elapsed() >= Duration::from_secs(20) {
                return Err(io::Error::other("PTY deadline exceeded"));
            }
            if let Some((origin, id)) = setup.take() {
                let apply = mount(model, tree, &id)
                    .ok_or_else(|| io::Error::other("failed to mount the empty session"))?;
                let Some(Projection::Waiting { input, .. }) = &mut model.session_mut().projection
                else {
                    return Err(io::Error::other("missing prompt mount"));
                };
                let (submit, prompt) = oneshot::channel();
                *input = Some(submit);
                worker = Some(tokio::spawn(async move {
                    let text = prompt.await.map_err(|_| io::Error::other("no input"))?;
                    existing_text_at_with_application(&origin, Binding::HttpSse, &id, &text, apply)
                        .await
                        .map_err(|_| io::Error::other("prompt did not complete"))
                }));
            }
            fold_ready(model, tree, &target);
            if stored.is_none()
                && let Some(Projection::Applied { execution, message }) =
                    &model.session().projection
            {
                let [ui::Item::Assistant { text, turn: None }] = rows(tree) else {
                    return Err(io::Error::other("expected exactly one committed answer"));
                };
                stored = Some((execution.clone(), message.clone(), text.clone()));
                return Ok(true);
            }
            Ok(false)
        },
    )
    .map_err(io::Error::other)?;

    // Ctrl-Q leaves the terminal before joining the one connection owner.
    let worker = worker.ok_or_else(|| io::Error::other("worker not started"))?;
    let answer = tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .map_err(|_| io::Error::other("client did not shut down"))?
        .map_err(|_| io::Error::other("client task failed"))??;
    let Some((execution, message, text)) = stored else {
        return Err(io::Error::other("answer was not installed"));
    };
    if execution != answer.execution
        || message != answer.value.id
        || answer.value.content.as_slice() != [ContentPart::Text(text)]
    {
        return Err(io::Error::other(
            "stored answer did not match the completed submission",
        ));
    }
    Ok(())
}
