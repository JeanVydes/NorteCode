//! CLI and TUI pin the same origin and bearer from user settings only.
use raep_net::Endpoint;

pub(crate) fn endpoint() -> Result<Endpoint, &'static str> {
    configured().map(|(endpoint, _)| endpoint)
}

pub(crate) fn configured() -> Result<(Endpoint, String), &'static str> {
    let settings = settings()?;
    Ok((endpoint_for(&settings)?, settings.agent_id))
}

pub(crate) fn settings() -> Result<norte_code_config::CliConfig, &'static str> {
    let path = norte_code_config::user_cli_path();
    let settings = norte_code_config::CliConfig::load(path.as_deref(), None)
        .map_err(|_| "invalid user CLI settings")?
        .config;
    Ok(settings)
}

pub(crate) fn endpoint_for(
    settings: &norte_code_config::CliConfig,
) -> Result<Endpoint, &'static str> {
    Endpoint::new(
        &settings.service_url,
        settings.service_auth.as_deref().unwrap_or(""),
    )
    .map_err(|_| "RAEP requires an authenticated HTTPS origin or literal HTTP loopback")
}
