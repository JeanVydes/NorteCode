//! Explicit running-host administration. A transport or policy error never falls
//! back to changing local files or starting a daemon.
use super::Command;
use norte_code_client::RestClient;

pub(super) fn run(command: Command) -> Result<(), String> {
    // Only the trusted user's CLI configuration selects the destination; a
    // workspace overlay cannot redirect a host administration request.
    let cli =
        norte_code_config::CliConfig::load(norte_code_config::user_cli_path().as_deref(), None)
            .map_err(|_| "invalid user CLI configuration; plugin request was not sent".to_owned())?
            .config;
    let client = RestClient::new(&cli.service_url, cli.service_auth.as_deref().unwrap_or(""))
        .map_err(|e| e.to_string())?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(dispatch(&client, &cli.agent_id, command))
}
async fn dispatch(
    client: &RestClient,
    configured_agent: &str,
    command: Command,
) -> Result<(), String> {
    let reply = match command {
        Command::Plan { .. } => {
            return Err("plan checks local declarations only; omit --live".into());
        }
        Command::Run { session, agent, command, arguments } => {
            let companion=client.streaming_companion(&session, agent.as_deref().unwrap_or(configured_agent)).map_err(|e|e.to_string())?;
            let (stream,controller)=companion.open_review_controller(&session).await.map_err(|_|"private controller unavailable; no action was sent (check bearer, session, agent and current controller)".to_owned())?;
            let result=controller.run_plugin_action(&command,arguments).await.map_err(|e|e.to_string());
            drop(stream);
            let message = result?;
            let text: String = message.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
            println!("{text}");
            return Ok(());
        }
        Command::List => {
            for row in client.plugins().await.map_err(|e| e.to_string())? {
                println!(
                    "{}: {}{}",
                    row.name,
                    if row.enabled { "enabled" } else { "disabled" },
                    row.load_error
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default()
                );
            }
            return Ok(());
        }
        Command::Add { url, package, all } => {
            client
                .install_plugin(&url, package.as_deref(), all || package.is_none())
                .await
        }
        Command::Remove { name } => client.remove_plugin(&name).await,
        Command::Disable { name } => client.set_plugin_enabled(&name, false).await,
        Command::Enable { name } => client.set_plugin_enabled(&name, true).await,
    }
    .map_err(|e| e.to_string())?;
    println!("{}: {}", reply.operation, reply.name);
    for row in client
        .plugins()
        .await
        .map_err(|e| format!("change applied; could not read running status: {e}"))?
    {
        if let Some(status) = row.load_error {
            eprintln!("{}: {status}", row.name);
        }
    }
    Ok(())
}
