//! Generic RAEP session reads. Only this CLI boundary handles user-supplied
//! open-ended operation JSON; the peer owns validation against its exact schema.
use super::{Binding, ExitCode, Read, error};
use norte_code_client::prompt;
use raep_types_v2::{ContractVersion, ExtensionName, OperationContractId, SessionId};
use std::io::Write;

const INPUT_BYTES: usize = 16 * 1024;
const RESULT_BYTES: usize = 48 * 1024;

pub(crate) fn operations() -> ExitCode {
    run(
        || {
            let endpoint = crate::connection::endpoint()?;
            Ok(runtime()?.block_on(prompt::session_reads(&endpoint, Binding::HttpSse))?)
        },
        1024 * 1024,
    )
}

pub(crate) fn read_operation(session: Option<String>, name: String, version: String) -> ExitCode {
    run(
        || {
            let session = SessionId::new(session.ok_or("provide --session-id")?)
                .map_err(|_| "invalid session id")?;
            let operation = OperationContractId {
                name: ExtensionName::new(name).map_err(|_| "invalid operation name")?,
                version: ContractVersion::new(version).map_err(|_| "invalid version")?,
            };
            let input = object(std::io::stdin().lock())?;
            let settings = crate::connection::settings()?;
            let endpoint = crate::connection::endpoint_for(&settings)?;
            let checkpoint = crate::checkpoint::Checkpoint::open(&settings, &session)?;
            let dialogue = prompt::ExistingTextSession::restore(
                endpoint,
                Binding::HttpSse,
                session,
                checkpoint.position(),
            );
            Ok(runtime()?
                .block_on(dialogue.read_operation::<serde_json::Value>(&operation, &input))?)
        },
        RESULT_BYTES,
    )
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn object(reader: impl Read) -> Result<serde_json::Map<String, serde_json::Value>, &'static str> {
    let mut bytes = Vec::new();
    reader
        .take(INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read operation input")?;
    if bytes.len() > INPUT_BYTES {
        return Err("operation input exceeds 16 KiB");
    }
    serde_json::from_slice(&bytes).map_err(|_| "expected one JSON object on stdin")
}

fn run<T: serde::Serialize>(
    action: impl FnOnce() -> Result<T, Box<dyn std::error::Error>>,
    limit: usize,
) -> ExitCode {
    let value = match action() {
        Ok(value) => value,
        Err(e) => return error("operation", &e.to_string()),
    };
    let Ok(mut bytes) = serde_json::to_vec(&value) else {
        return error("operation", "cannot encode result");
    };
    if bytes.len() > limit {
        return error("operation", "result exceeds the local output bound");
    }
    bytes.push(b'\n');
    match std::io::stdout().lock().write_all(&bytes) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => error("operation", "cannot write result"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_one_bounded_json_object() {
        assert!(object("{}".as_bytes()).is_ok());
        for invalid in ["", "[]", "null", "{} {}", "1"] {
            assert!(object(invalid.as_bytes()).is_err());
        }
        assert!(object(std::io::repeat(b' ')).is_err());
    }
}
