//! Explicit running-host administration. A transport or policy error never falls
//! back to changing local files or starting a daemon.
use super::Command;

pub(super) fn run(command: Command) -> Result<(), String> {
    let action = match command {
        Command::Plan { .. } => {
            return Err("plan checks local declarations only; omit --live".into());
        }
        Command::Run { .. } => "controller action",
        Command::List => "list",
        Command::Add { .. } => "install",
        Command::Remove { .. } => "remove",
        Command::Disable { .. } => "disable",
        Command::Enable { .. } => "enable",
    };
    Err(format!(
        "Plugin {action} requires an authorized RAEP 2 operation; no request was sent and no files were changed"
    ))
}
