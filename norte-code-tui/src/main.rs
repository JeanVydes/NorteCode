//! Standalone terminal entry point. Both executables resolve sessions in the shared client.
#![forbid(unsafe_code)]

use norte_code_client::prompt::{Binding, open_session};
use raep_net::Endpoint;
use std::io::{self, IsTerminal};

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("interactive terminal required"));
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    let existing = match args.as_slice() {
        [] => None,
        [flag, id] if flag == "--session-id" => Some(id.as_str()),
        _ => return Err(io::Error::other("usage: norte-code-tui [--session-id ID]")),
    };
    let path = norte_code_config::user_cli_path();
    let config = norte_code_config::CliConfig::load(path.as_deref(), None)
        .map_err(|_| io::Error::other("invalid client configuration"))?
        .config;
    let auth = config
        .service_auth
        .as_deref()
        .ok_or_else(|| io::Error::other("service authentication required"))?;
    let endpoint = Endpoint::new(&config.service_url, auth)
        .map_err(|_| io::Error::other("invalid service endpoint"))?;
    let agent = existing.is_none().then_some(config.agent_id.as_str());
    let session = open_session(&endpoint, Binding::HttpSse, agent, existing)
        .await
        .map_err(|_| io::Error::other("cannot open session"))?;
    norte_code_tui::run_prompt(endpoint, session)
        .await
        .map_err(io::Error::other)
}
