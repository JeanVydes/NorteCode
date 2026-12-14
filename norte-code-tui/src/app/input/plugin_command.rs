use crate::client::PluginOp;
use crate::private_actions::Input;
use norte_code_client::PluginSummary;

pub(super) fn parse_manager(
    input: &str,
    args: &[&str],
) -> Result<super::slash_command::SlashCommand, super::slash_command::SlashCommandError> {
    use super::slash_command::{SlashCommand, SlashCommandError};
    match args {
        ["run" | "choose" | "close" | "summary", ..] => private(input)
            .map(SlashCommand::PrivateAction)
            .ok_or(SlashCommandError::InvalidArguments),
        ["list"] => Ok(SlashCommand::ListPlugins),
        _ => parse(args)
            .map(SlashCommand::ManagePlugin)
            .map_err(|()| SlashCommandError::InvalidArguments),
    }
}

pub(super) fn open_list(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<crate::client::UiCommand>>,
    model: &crate::ui_model::UiModel,
) {
    use crate::{client::UiCommand, ui};
    if let Some(overlay) = tree.find_mut::<ui::PluginListOverlay>("plugin_list_overlay") {
        overlay.open(model.plugins.clone());
        if commands.is_some() {
            overlay.set_loading(true);
        } else {
            overlay.fail("service is not connected".to_owned());
        }
    }
    if let Some(commands) = commands
        && let Err(error) = commands.try_send(UiCommand::RefreshPlugins)
        && let Some(overlay) = tree.find_mut::<ui::PluginListOverlay>("plugin_list_overlay")
    {
        overlay.fail(format!("could not request plugin list: {error}"));
    }
}

pub(super) fn parse(args: &[&str]) -> Result<PluginOp, ()> {
    match args {
        ["install", url] if !url.is_empty() => Ok(PluginOp::InstallAll {
            url: (*url).to_owned(),
        }),
        ["install", url, names] if !url.is_empty() => {
            let packages: Vec<String> =
                names.split(',').map(str::trim).map(str::to_owned).collect();
            if packages.iter().any(String::is_empty) {
                return Err(());
            }
            if packages.len() == 1 {
                Ok(PluginOp::Install {
                    url: (*url).to_owned(),
                    package: packages.into_iter().next(),
                })
            } else {
                Ok(PluginOp::InstallMany {
                    url: (*url).to_owned(),
                    packages,
                })
            }
        }
        ["enable", name] => Ok(PluginOp::SetEnabled {
            name: (*name).to_owned(),
            enabled: true,
        }),
        ["disable", name] => Ok(PluginOp::SetEnabled {
            name: (*name).to_owned(),
            enabled: false,
        }),
        ["remove", name] => Ok(PluginOp::Remove {
            name: (*name).to_owned(),
        }),
        ["update"] => Ok(PluginOp::Update { name: None }),
        ["update", name] => Ok(PluginOp::Update {
            name: Some((*name).to_owned()),
        }),
        _ => Err(()),
    }
}

pub(super) fn private(input: &str) -> Option<crate::private_actions::Input> {
    let (_, mut tail) = input.trim_start().split_once(char::is_whitespace)?;
    tail = tail.trim_start();
    let args: Vec<_> = tail.split_ascii_whitespace().collect();
    match args.as_slice() {
        ["run", name, "--args-json", ..] => {
            let tail = tail
                .strip_prefix("run")?
                .trim_start()
                .strip_prefix(name)?
                .trim_start()
                .strip_prefix("--args-json")?
                .trim_start();
            let values = serde_json::from_str::<Vec<String>>(tail).ok()?;
            Some(Input::Run((*name).into(), values))
        }
        ["run", name, rest @ ..] if !name.is_empty() => Some(Input::Run(
            (*name).into(),
            rest.iter().map(|s| (*s).to_owned()).collect(),
        )),
        ["choose", number] => number
            .parse::<std::num::NonZeroUsize>()
            .ok()
            .map(|n| Input::Choose(n.get())),
        ["summary", action, source, total, output] => {
            let total = total.parse().ok()?;
            let output = output.parse().ok()?;
            (output > 0 && output <= total)
                .then(|| Input::Summary((*action).into(), (*source).into(), total, output))
        }
        ["close"] => Some(Input::Close),
        _ => None,
    }
}

pub(super) fn suggestions(input: &str, plugins: &[PluginSummary]) -> Vec<String> {
    let Some(args) = input.strip_prefix("/plugin ") else {
        return Vec::new();
    };
    if !args.contains(' ') {
        return [
            "run", "choose", "close", "summary", "list", "enable", "disable", "install", "update",
            "remove",
        ]
        .into_iter()
        .filter(|action| action.starts_with(args))
        .map(|action| format!("/plugin {action} "))
        .collect();
    }
    let Some((action, prefix)) = args.split_once(' ') else {
        return Vec::new();
    };
    if !matches!(action, "enable" | "disable" | "update" | "remove") || prefix.contains(' ') {
        return Vec::new();
    }
    plugins
        .iter()
        .filter(|plugin| match action {
            "enable" => !plugin.enabled,
            "disable" => plugin.enabled,
            _ => true,
        })
        .filter(|plugin| plugin.name.starts_with(prefix))
        .map(|plugin| format!("/plugin {action} {}", plugin.name))
        .collect()
}

pub(super) fn invoke(
    tree: &mut terminalui::Tree,
    model: &crate::ui_model::UiModel,
    action: &crate::private_actions::Input,
) {
    use crate::ui::{CommandDock, Composer};
    let Some(dock) = tree.find_mut::<CommandDock>("command_dock") else {
        return;
    };
    let Some(key) = model.session().key.as_ref() else {
        dock.show("Open a session first", false);
        return;
    };
    if model.session().control_mode != Some(norte_code_wire::ControlRole::Controller) {
        dock.show_for_session(
            key.as_str(),
            "Private plugin actions require control of this session",
            false,
        );
        return;
    }
    if let Err(message) = dock.private.send(key, action) {
        dock.show_for_session(key.as_str(), message, false);
        return;
    }
    // Don't save private command names, arguments or selections in composer history.
    if let Some(composer) = tree.find_mut::<Composer>("composer") {
        composer.clear();
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/app/input/plugin_command.rs"]
mod tests;
