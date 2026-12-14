//! Private, explicit selection of the already provisioned local TUI session.
use super::{isolated, snapshot};
use raep_types_v2::SessionId;
use serde::Deserialize;
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientSnapshot {
    workspace: PathBuf,
    endpoint: String,
    session: SessionId,
    service_auth: String,
}

fn decode(bytes: &[u8]) -> io::Result<ClientSnapshot> {
    // Serde also accepts structs represented as positional arrays.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    serde_json::from_slice(bytes).map_err(|_| io::ErrorKind::InvalidInput.into())
}

fn load(path: &Path) -> io::Result<(SocketAddr, ClientSnapshot)> {
    let input = decode(&snapshot::read_bytes(path)?)?;
    snapshot::workspace(&input.workspace)?;
    let address = snapshot::endpoint(&input.endpoint)?;
    if address.ip() != Ipv4Addr::LOCALHOST {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((address, input))
}

pub(crate) fn local_prompt(path: &Path) -> Result<(), String> {
    isolated()?;
    let (address, input) =
        load(path).map_err(|_| "invalid private local RAEP 2 client snapshot")?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|_| "could not start the local prompt runtime")?;
    runtime
        .block_on(norte_code_tui::run_local_prompt(
            address,
            &input.service_auth,
            input.session,
        ))
        .map_err(|_| "local RAEP 2 prompt failed; reconcile before retrying".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_complete_named_client_snapshot_is_accepted() {
        let fields = r#""workspace":"/work","endpoint":"http://127.0.0.1:1","session":"s""#;
        let auth = r#""service_auth":"test""#;
        assert!(decode(format!("{{{fields},{auth}}}").as_bytes()).is_ok());
        for invalid in [
            format!("{{{fields}}}"),
            format!("{{{fields},{auth},{auth}}}"),
            format!(r#"{{{fields},{auth},"owner":"unauthorized"}}"#),
            format!("{{{fields},{auth}}}{{}}"),
            r#"["/work","http://127.0.0.1:1","s","test"]"#.to_owned(),
        ] {
            assert!(decode(invalid.as_bytes()).is_err());
        }
    }
}
