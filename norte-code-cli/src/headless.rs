//! Noninteractive input and discovery. Neither requires a writable user profile.
use super::{Cli, prompt};
use norte_code_client::RestClient;
use std::io::Read;
use std::process::ExitCode;

const MAX_PROMPT_BYTES: usize = 1024 * 1024;

pub(super) fn invoke(prompt: String, cli: Cli) -> ExitCode {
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
    let persona = match cli.agent_file.as_deref().map(read_persona).transpose() {
        Ok(value) => value,
        Err(reason) => return error("configuration", &reason),
    };
    let options = prompt::Options {
        persona,
        persists: cli.persists,
        session_id: cli.session_id,
        stream: cli.stream,
        timeout_s: cli.timeout,
        agent: cli.agent,
        thinking: cli.thinking,
        provider: cli.provider,
        model: cli.model,
    };
    match prompt::run(&prompt, mode, &options) {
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

pub(super) fn read_persona(
    path: &std::path::Path,
) -> Result<norte_code_wire::overrides::EphemeralAgent, String> {
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(|e| format!("cannot open agent file: {e}"))?;
    file.take(65537)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read agent file: {e}"))?;
    if bytes.len() > 65536 {
        return Err("agent file exceeds 64 KiB".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| {
        "expected a JSON object with only nonblank instructions (at most 16 KiB)".into()
    })
}

pub(super) fn error(kind: &str, message: &str) -> ExitCode {
    eprintln!("{}", serde_json::json!({"kind":kind,"message":message}));
    ExitCode::FAILURE
}

pub(super) fn list(json: bool) -> ExitCode {
    let result = (|| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let client = RestClient::new(
            &crate::service::service_url(),
            &crate::service::service_auth(),
        )?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut ids: Vec<_> = runtime
            .block_on(client.agents())?
            .into_iter()
            .map(|agent| agent.id)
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
