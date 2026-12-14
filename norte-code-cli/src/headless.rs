//! Durable headless prompts and read-only discovery.
use super::{Cli, prompt};
use norte_code_client::prompt::{Binding, discover};
use std::io::Read;
use std::process::ExitCode;

mod operations;
pub(super) use operations::{operations, read_operation};

const MAX_PROMPT_BYTES: usize = 1024 * 1024;

#[derive(clap::Args)]
pub(super) struct AgentSource {
    /// Unavailable on this host: private tool review requires controller authority.
    #[arg(long, requires="prompt", conflicts_with_all=["raw","transcript","stream"])]
    review_tools: bool,
    /// Unavailable on this host: use a registered agent instead.
    #[arg(long,requires="prompt",conflicts_with_all=["agent","agent_override","session_id"],value_name="FILE|-")]
    agent_file: Option<std::path::PathBuf>,
    /// Unavailable on this host: agent overrides are not accepted.
    #[arg(long,requires="agent",conflicts_with_all=["agent_file","session_id"],value_name="FILE|-")]
    agent_override: Option<std::path::PathBuf>,
}

pub(super) fn invoke(prompt: String, cli: Cli) -> ExitCode {
    if cli.command.is_some() {
        return error("configuration", "do not combine --prompt with a command");
    }
    if cli.session_id.is_none() && !cli.persists {
        return error(
            "configuration",
            "ephemeral sessions unavailable: use --persists to create a durable session or --session-id to resume",
        );
    }
    if cli.agent_source.review_tools
        || cli.agent_source.agent_file.is_some()
        || cli.agent_source.agent_override.is_some()
        || cli.thinking.is_some()
        || cli.provider.is_some()
        || cli.model.is_some()
        || cli.raw
        || cli.stream
        || cli.transcript
    {
        return error(
            "configuration",
            "the host does not expose this prompt option over RAEP 2; no request sent",
        );
    }
    let settings = match crate::connection::settings() {
        Ok(settings) => settings,
        Err(reason) => return error("configuration", reason),
    };
    let endpoint = match crate::connection::endpoint_for(&settings) {
        Ok(endpoint) => endpoint,
        Err(reason) => return error("configuration", reason),
    };
    let path = cli
        .agent_source
        .agent_file
        .as_deref()
        .or(cli.agent_source.agent_override.as_deref());
    if prompt == "-" && path == Some(std::path::Path::new("-")) {
        return error(
            "configuration",
            "stdin cannot supply both the prompt and the agent definition",
        );
    }
    let prompt = match prompt_input(prompt) {
        Ok(value) => value,
        Err(reason) => return error("rejected", &reason),
    };
    let mode = if cli.raw {
        prompt::Mode::Raw
    } else if cli.transcript {
        prompt::Mode::Transcript
    } else {
        prompt::Mode::Answer
    };
    let selection = match path
        .map(|p| read_selection(p, cli.agent_source.agent_override.is_some()))
        .transpose()
    {
        Ok(value) => value,
        Err(reason) => return error("configuration", &reason),
    };
    let options = prompt::Options {
        settings: Some(settings),
        selection,
        review_tools: cli.agent_source.review_tools,
        persists: cli.persists,
        session_id: cli.session_id,
        stream: cli.stream,
        timeout_s: cli.timeout,
        agent: cli.agent,
        thinking: cli.thinking,
        provider: cli.provider,
        model: cli.model,
    };
    match prompt::run_prompt(&prompt, mode, &options, endpoint) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("{}", failure.to_json());
            ExitCode::FAILURE
        }
    }
}

pub(super) fn prompt_input(input: String) -> Result<String, String> {
    if input == "-" {
        read_prompt(std::io::stdin().lock())
    } else {
        Ok(input)
    }
}

fn read_prompt(input: impl Read) -> Result<String, String> {
    let mut bytes = Vec::new();
    input
        .take((MAX_PROMPT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("could not read stdin: {error}"))?;
    if bytes.len() > MAX_PROMPT_BYTES {
        return Err("stdin exceeds 1 MiB".into());
    }
    let prompt = String::from_utf8(bytes).map_err(|_| "stdin is not UTF-8")?;
    if prompt.trim().is_empty() {
        return Err("stdin contains no prompt".into());
    }
    Ok(prompt)
}

pub(super) fn read_selection(
    path: &std::path::Path,
    patch: bool,
) -> Result<norte_code_config::AgentSelection, String> {
    let mut input: Box<dyn Read> = if path == std::path::Path::new("-") {
        Box::new(std::io::stdin().lock())
    } else {
        if !std::fs::metadata(path)
            .map_err(|e| e.to_string())?
            .is_file()
        {
            return Err("agent source is not a regular file".into());
        }
        Box::new(std::fs::File::open(path).map_err(|e| format!("cannot open agent source: {e}"))?)
    };
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take((MAX_PROMPT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read agent source: {e}"))?;
    if bytes.len() > MAX_PROMPT_BYTES {
        return Err("agent source exceeds 1 MiB".into());
    }
    if patch {
        Ok(norte_code_config::AgentSelection::Override(Box::new(
            strict(&bytes)?,
        )))
    } else {
        Ok(norte_code_config::AgentSelection::Definition(Box::new(
            strict(&bytes)?,
        )))
    }
}
fn strict<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let mut unknown = false;
    let value = serde_ignored::deserialize(&mut decoder, |_| unknown = true)
        .map_err(|_| "invalid agent settings".to_owned())?;
    decoder
        .end()
        .map_err(|_| "unexpected content after agent settings".to_owned())?;
    if unknown {
        return Err("agent source contains an unknown field".into());
    }
    Ok(value)
}

pub(super) fn error(kind: &str, message: &str) -> ExitCode {
    eprintln!("{}", serde_json::json!({"kind":kind,"message":message}));
    ExitCode::FAILURE
}

pub(super) fn list(json: bool) -> ExitCode {
    let result = (|| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let endpoint = crate::connection::endpoint()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut ids: Vec<_> = runtime
            .block_on(discover(&endpoint, Binding::HttpSse))?
            .agents
            .into_iter()
            .map(|agent| agent.id.as_str().to_owned())
            .collect();
        ids.sort();
        Ok(ids)
    })();
    match result {
        Ok(ids) => {
            if json {
                println!("{}", serde_json::json!(ids));
            } else {
                for id in ids {
                    println!("{id}");
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => error("service", &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn piped_prompt_preserves_content_and_rejects_invalid_input() {
        assert_eq!(read_prompt("á\n".as_bytes()).unwrap(), "á\n");
        assert!(read_prompt("  ".as_bytes()).is_err());
        assert!(read_prompt(&[255][..]).is_err());
        assert!(read_prompt(std::io::repeat(b'x')).is_err());
    }
}
