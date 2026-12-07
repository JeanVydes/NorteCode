use super::{down, probe, service_url, up};
use std::time::Duration;

pub fn prepare_for_tui(_active: bool, force: bool) -> Result<(), String> {
    let path = norte_code_protocol::config::user_cli_path();
    let config = norte_code_protocol::config::CliConfig::load(path.as_deref(), None)
        .map_err(|error| format!("could not read client config: {error}"))?
        .config;
    let url = service_url();
    if config.service_type == norte_code_protocol::config::ServiceType::Remote {
        return Ok(());
    }
    if !force {
        return if probe(&url) { Ok(()) } else { up() };
    }
    restart_local(&url, down, probe, up)?;
    // Wait a bit more in case probe lagged.
    for _ in 0..20 {
        if probe(&url) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("service did not become ready at {url}"))
}

pub(crate) fn stop_after_tui() -> Result<(), String> {
    let path = norte_code_protocol::config::user_cli_path();
    let config = norte_code_protocol::config::CliConfig::load(path.as_deref(), None)
        .map_err(|error| format!("could not read client config: {error}"))?
        .config;
    if config.service_type == norte_code_protocol::config::ServiceType::Remote {
        Ok(())
    } else {
        down()
    }
}

pub(super) fn restart_local(
    url: &str,
    stop: impl FnOnce() -> Result<(), String>,
    is_running: impl FnOnce(&str) -> bool,
    start: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    stop()?;
    if is_running(url) {
        return Err(format!(
            "service at {url} is still running; cannot start a service for this workspace"
        ));
    }
    start()
}
