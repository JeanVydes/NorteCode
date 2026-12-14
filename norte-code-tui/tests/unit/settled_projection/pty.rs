//! Opt-in PTY subprocess fixture. It owns no daemon or legacy connection.
//! Its caller provisions the session and observes the HTTP/SSE wire.
use super::{SessionId, dialogue::run_prompt};
use raep_net::Endpoint;
use std::{
    fs,
    io::{self, IsTerminal},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

fn private_file(path: &Path) -> io::Result<String> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.len() > 16_384 {
        return Err(io::Error::other("expected a private PTY fixture file"));
    }
    fs::read_to_string(path)
}

#[derive(serde::Deserialize)]
struct Settings {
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
    if settings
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
    run_prompt(endpoint, session)
        .await
        .map_err(io::Error::other)
}
