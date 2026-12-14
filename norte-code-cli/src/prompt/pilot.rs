//! One user-selected delivery for -p. Never discover a protocol from a token,
//! reachability or agent profile, or retry a failed pilot through REST.
use super::{Cli, prompt};
use crate::service;
use norte_code_client::prompt::{Binding, PromptError, existing_text_at};
use norte_code_config::PromptProtocol;
use prompt::{Failure, FailureKind, Mode, Options};
use raep_net::Endpoint;
use raep_types_v2::{ContentPart, SessionId};
use std::net::SocketAddr;

pub(super) enum Route {
    Legacy {
        url: String,
        token: String,
    },
    Local {
        endpoint: Endpoint,
        session: SessionId,
    },
}

#[derive(serde::Deserialize)]
struct Selection {
    #[serde(deserialize_with = "PromptProtocol::from_string")]
    prompt_protocol: PromptProtocol,
}

#[derive(serde::Deserialize)]
struct LocalSettings {
    service_url: String,
    service_auth: String,
}

pub(super) fn load(cli: &Cli, path: Option<&std::path::Path>) -> Result<Route, &'static str> {
    let Some(path) = path else {
        return select(cli, "{}");
    };
    if !path.is_absolute() {
        return Err("the user cli.json path must be absolute");
    }
    match std::fs::read_to_string(path) {
        Ok(raw) => select(cli, &raw),
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) =>
        {
            select(cli, "{}")
        }
        Err(_) => Err("could not read the user cli.json"),
    }
}

fn select(cli: &Cli, raw: &str) -> Result<Route, &'static str> {
    // Tolerate unrelated settings but never choose a protocol from a damaged file.
    // Once opted in, require the explicit origin and credential from this same
    // snapshot. Decode from the text to reject duplicate keys.
    let settings: serde_json::Value =
        serde_json::from_str(raw).map_err(|_| "invalid JSON in the user cli.json")?;
    if !settings.is_object() {
        return Err("the user cli.json must be an object");
    }
    let protocol = if settings.get("prompt_protocol").is_some() {
        serde_json::from_str::<Selection>(raw)
            .map_err(|_| "invalid prompt_protocol in the user cli.json")?
            .prompt_protocol
    } else {
        PromptProtocol::Legacy
    };
    match protocol {
        PromptProtocol::Legacy => {
            let (url, token) = service::legacy_connection(&settings);
            Ok(Route::Legacy { url, token })
        }
        PromptProtocol::Raep2HttpSseLocal => {
            let session = session(cli)?;
            let settings = serde_json::from_str::<LocalSettings>(raw)
                .map_err(|_| "RAEP 2 requires explicit service_url and service_auth")?;
            let address = settings
                .service_url
                .strip_prefix("http://")
                .and_then(|s| s.strip_suffix('/').unwrap_or(s).parse::<SocketAddr>().ok())
                .filter(|addr| addr.ip().is_loopback() && addr.port() != 0)
                .ok_or("RAEP 2 requires a literal HTTP loopback address and nonzero port")?;
            let endpoint = Endpoint::new(&format!("http://{address}"), &settings.service_auth)
                .map_err(|_| "invalid local RAEP 2 endpoint or bearer token")?;
            Ok(Route::Local { endpoint, session })
        }
    }
}

fn session(cli: &Cli) -> Result<SessionId, &'static str> {
    if cli.stream
        || cli.raw
        || cli.transcript
        || cli.persists
        || cli.timeout.is_some()
        || cli.agent.is_some()
        || cli.provider.is_some()
        || cli.model.is_some()
        || cli.thinking.is_some()
        || cli.force
        || cli.command.is_some()
        || cli.agent_source.review_tools
        || cli.agent_source.agent_file.is_some()
        || cli.agent_source.agent_override.is_some()
    {
        return Err(
            "local RAEP 2 supports only -p PROMPT --session-id SESSION; remove other flags",
        );
    }
    let id = cli
        .session_id
        .as_deref()
        .ok_or("local RAEP 2 requires --session-id")?;
    SessionId::new(id).map_err(|_| "invalid RAEP 2 session identifier")
}

impl Route {
    pub(super) fn run(self, input: &str, mode: Mode, options: &Options) -> Result<(), Failure> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Failure {
                kind: FailureKind::Runtime,
                message: format!("could not start the runtime: {error}"),
                session: None,
            })?;
        match self {
            Self::Legacy { url, token } => {
                runtime.block_on(prompt::run_prompt(input, mode, options, &url, &token))
            }
            Self::Local { endpoint, session } => {
                runtime.block_on(answer(&endpoint, &session, input))
            }
        }
    }
}

async fn answer(endpoint: &Endpoint, session: &SessionId, input: &str) -> Result<(), Failure> {
    let reply = existing_text_at(endpoint, Binding::HttpSse, session, input)
        .await
        .map_err(failure)?;
    let mut text = String::new();
    for part in reply.value.content.as_slice() {
        let ContentPart::Text(fragment) = part else {
            return Err(failure(PromptError::OutcomeUnknown));
        };
        text.push_str(fragment);
    }
    prompt::print_answer(&text);
    Ok(())
}

// Remote error codes may contain arbitrary strings. Never print them, the
// connection details, or a claim of cancellation on a transport interruption.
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

#[cfg(test)]
#[path = "../../tests/unit/prompt_pilot.rs"]
mod tests;
