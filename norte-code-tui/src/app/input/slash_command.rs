//! Parsing and completing commands entered at the start of the composer.

use norte_code_client::PluginSummary;
use norte_code_wire::{Reasoning, ReasoningInfo};

use crate::ui_model::SendMode;

pub(super) const COMMANDS: [CommandDefinition; 22] = [
    CommandDefinition {
        name: CommandName::PluginManager,
        usage: "/plugin",
    },
    CommandDefinition {
        name: CommandName::Host,
        usage: "/host",
    },
    CommandDefinition {
        name: CommandName::ClearData,
        usage: "/clear-data",
    },
    CommandDefinition {
        name: CommandName::Theme,
        usage: "/theme",
    },
    CommandDefinition {
        name: CommandName::Diff,
        usage: "/diff",
    },
    CommandDefinition {
        name: CommandName::Rail,
        usage: "/rail",
    },
    CommandDefinition {
        name: CommandName::ToolVerbosity,
        usage: "/tool-verbosity",
    },
    CommandDefinition {
        name: CommandName::ToolGrouping,
        usage: "/tool-grouping",
    },
    CommandDefinition {
        name: CommandName::ToolOutput,
        usage: "/tool-output-expand",
    },
    CommandDefinition {
        name: CommandName::ChartDensity,
        usage: "/charts-density",
    },
    CommandDefinition {
        name: CommandName::ChartContrast,
        usage: "/charts-contrast",
    },
    CommandDefinition {
        name: CommandName::ChartDotSize,
        usage: "/charts-dot-size",
    },
    CommandDefinition {
        name: CommandName::Artifacts,
        usage: "/artifacts",
    },
    CommandDefinition {
        name: CommandName::Plans,
        usage: "/plans",
    },
    CommandDefinition {
        name: CommandName::Compact,
        usage: "/compact",
    },
    CommandDefinition {
        name: CommandName::Agent,
        usage: "/agent",
    },
    CommandDefinition {
        name: CommandName::New,
        usage: "/new",
    },
    CommandDefinition {
        name: CommandName::Models,
        usage: "/models [provider/model]",
    },
    CommandDefinition {
        name: CommandName::Open,
        usage: "/open",
    },
    CommandDefinition {
        name: CommandName::Reasoning,
        usage: "/reasoning",
    },
    CommandDefinition {
        name: CommandName::Queue,
        usage: "/queue",
    },
    CommandDefinition {
        name: CommandName::Debug,
        usage: "/debug",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CommandName {
    PluginManager,
    Host,
    ClearData,
    Theme,
    Diff,
    Rail,
    ToolVerbosity,
    ToolGrouping,
    ToolOutput,
    ChartDensity,
    ChartContrast,
    ChartDotSize,

    Plans,
    Artifacts,
    Agent,
    Compact,
    New,
    Models,
    Open,
    Reasoning,
    Queue,
    Debug,
}

impl CommandName {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::PluginManager => "/plugin",
            Self::Host => "/host",
            Self::ClearData => "/clear-data",
            Self::Theme => "/theme",
            Self::Diff => "/diff",
            Self::Rail => "/rail",
            Self::ToolVerbosity => "/tool-verbosity",
            Self::ToolGrouping => "/tool-grouping",
            Self::ToolOutput => "/tool-output-expand",
            Self::ChartDensity => "/charts-density",
            Self::ChartContrast => "/charts-contrast",
            Self::ChartDotSize => "/charts-dot-size",
            Self::Plans => "/plans",
            Self::Artifacts => "/artifacts",
            Self::Compact => "/compact",
            Self::Agent => "/agent",
            Self::New => "/new",
            Self::Models => "/models",
            Self::Open => "/open",
            Self::Reasoning => "/reasoning",
            Self::Queue => "/queue",
            Self::Debug => "/debug",
        }
    }

    /// The shared name of this command, which is what a plugin may not take.
    #[cfg(test)]
    pub(super) fn reserved(self) -> norte_code_wire::builtin::SlashCommand {
        use norte_code_wire::builtin::SlashCommand as Builtin;
        match self {
            Self::PluginManager => Builtin::Plugin,
            Self::Host => Builtin::Host,
            Self::ClearData => Builtin::ClearData,
            Self::Theme => Builtin::Theme,
            Self::Diff => Builtin::Diff,
            Self::Rail => Builtin::Rail,
            Self::ToolVerbosity => Builtin::ToolVerbosity,
            Self::ToolGrouping => Builtin::ToolGrouping,
            Self::ToolOutput => Builtin::ToolOutputExpand,
            Self::ChartDensity => Builtin::ChartsDensity,
            Self::ChartContrast => Builtin::ChartsContrast,
            Self::ChartDotSize => Builtin::ChartsDotSize,
            Self::Plans => Builtin::Plans,
            Self::Artifacts => Builtin::Artifacts,
            Self::Agent => Builtin::Agent,
            Self::Compact => Builtin::Compact,
            Self::New => Builtin::New,
            Self::Models => Builtin::Models,
            Self::Open => Builtin::Open,
            Self::Reasoning => Builtin::Reasoning,
            Self::Queue => Builtin::Queue,
            Self::Debug => Builtin::Debug,
        }
    }

    fn parse(label: &str) -> Option<Self> {
        COMMANDS
            .iter()
            .find(|command| command.name.label() == label)
            .map(|command| command.name)
    }
}

pub(super) struct CommandDefinition {
    pub(super) name: CommandName,
    pub(super) usage: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReasoningEffort {
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl ReasoningEffort {
    pub(super) const ALL: [Self; 6] = [
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::XHigh,
        Self::Max,
    ];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|effort| effort.label() == value)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SlashCommand {
    ManagePlugin(crate::client::PluginOp),
    PrivateAction(crate::private_actions::Input),
    ListPlugins,
    Host,
    ClearData,
    Preference(super::preferences::PreferenceCommand),
    Plans,
    Artifacts,
    Compact,
    SetCompaction(norte_code_wire::CompactionSetting),
    ConfigureAgent {
        agent: String,
        change: norte_code_wire::AgentEdit,
    },
    McpOverlay,
    New(Option<crate::client::NewSessionModel>),
    /// Open the Models tab, or select a model for the session.
    Models(Option<(String, String)>),
    /// Forget a provider's saved key, as Ctrl-D does on the Models page.
    DeleteKey(String),
    Open(Box<norte_code_wire::SessionSummary>),
    SetReasoning(Reasoning),
    SetQueueMode(SendMode),
    ToggleDebug,
    Plugin {
        command: String,
        arguments: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlashCommandError {
    UnknownCommand,
    InvalidArguments,
    UnsupportedEffort,
    CannotDisable,
    UnsupportedBudget,
    InvalidBudget,
    BudgetTooLarge,
    UnknownSession,
    UnknownProvider,
    UnknownModel,
}

impl std::fmt::Display for SlashCommandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::UnknownCommand => "unknown command",
            Self::InvalidArguments => "invalid command arguments",
            Self::UnsupportedEffort => {
                "that reasoning effort is not supported by the selected model"
            }
            Self::CannotDisable => "the selected model does not allow reasoning to be disabled",
            Self::UnsupportedBudget => "the selected model does not accept a reasoning budget",
            Self::InvalidBudget => "budget must be a positive whole number of tokens",
            Self::BudgetTooLarge => "budget exceeds the selected model's maximum",
            Self::UnknownSession => "no matching session",
            Self::UnknownProvider => "unknown provider",
            Self::UnknownModel => "model does not belong to that provider",
        })
    }
}

pub(super) fn is_path_input(input: &str) -> bool {
    input
        .split_ascii_whitespace()
        .next()
        .is_some_and(|token| token.starts_with('/') && token[1..].contains('/'))
}

pub(super) fn parse(
    input: &str,
    reasoning: Option<&ReasoningInfo>,
    plugins: &[PluginSummary],
    sessions: &[norte_code_wire::SessionSummary],
    models: &[norte_code_wire::ModelInfo],
) -> Result<SlashCommand, SlashCommandError> {
    let mut parts = input.split_ascii_whitespace();
    let label = parts.next().ok_or(SlashCommandError::UnknownCommand)?;
    let args = parts.collect::<Vec<_>>();
    if let Some(result) = super::preferences::parse(label, &args) {
        return result
            .map(SlashCommand::Preference)
            .map_err(|()| SlashCommandError::InvalidArguments);
    }
    match CommandName::parse(label) {
        Some(CommandName::PluginManager)
            if matches!(args.first(), Some(&("run" | "choose" | "close"))) =>
        {
            super::plugin_command::private(input)
                .map(SlashCommand::PrivateAction)
                .ok_or(SlashCommandError::InvalidArguments)
        }
        Some(CommandName::PluginManager) if args.as_slice() == ["list"] => {
            Ok(SlashCommand::ListPlugins)
        }
        Some(CommandName::PluginManager) => super::plugin_command::parse(&args)
            .map(SlashCommand::ManagePlugin)
            .map_err(|()| SlashCommandError::InvalidArguments),
        Some(CommandName::Host) if args.is_empty() => Ok(SlashCommand::Host),
        Some(CommandName::Agent) => parse_agent(&args),
        Some(CommandName::ClearData) if args.is_empty() => Ok(SlashCommand::ClearData),
        Some(CommandName::Artifacts) if args.is_empty() => Ok(SlashCommand::Artifacts),
        Some(CommandName::Plans) if args.is_empty() => Ok(SlashCommand::Plans),
        Some(CommandName::Compact) => parse_compact(&args),
        Some(CommandName::Debug) if args.is_empty() => Ok(SlashCommand::ToggleDebug),
        Some(CommandName::New) => parse_new(&args, models),
        Some(CommandName::Models) => parse_models(&args, models),
        Some(CommandName::Open) => parse_open(&args, sessions),
        Some(CommandName::Reasoning) => parse_reasoning(&args, reasoning),
        Some(CommandName::Queue) => parse_queue_mode(&args),
        Some(
            CommandName::Host
            | CommandName::Debug
            | CommandName::Plans
            | CommandName::Artifacts
            | CommandName::ClearData
            | CommandName::Theme
            | CommandName::Diff
            | CommandName::Rail
            | CommandName::ToolVerbosity
            | CommandName::ToolGrouping
            | CommandName::ToolOutput
            | CommandName::ChartDensity
            | CommandName::ChartContrast
            | CommandName::ChartDotSize,
        ) => Err(SlashCommandError::InvalidArguments),
        None => parse_plugin(label, args, plugins),
    }
}

/// `/compact` compacts now, or sets one compaction setting.
///
/// The bare form is the action it always was; `set` names the setting, so a
/// person changes the threshold without opening a file.
fn parse_compact(arguments: &[&str]) -> Result<SlashCommand, SlashCommandError> {
    match arguments {
        [] => Ok(SlashCommand::Compact),
        ["set", setting, value] => {
            let setting = match *setting {
                "enabled" => {
                    let enabled = match *value {
                        "true" | "on" => true,
                        "false" | "off" => false,
                        _ => return Err(SlashCommandError::InvalidArguments),
                    };
                    norte_code_wire::CompactionSetting::Enabled { enabled }
                }
                "threshold" => {
                    let threshold = value
                        .parse::<f64>()
                        .map_err(|_| SlashCommandError::InvalidArguments)?;
                    norte_code_wire::CompactionSetting::Threshold { threshold }
                }
                "trigger" => {
                    let trigger = match *value {
                        "idle" => norte_code_wire::CompactionWhen::Idle,
                        "eager" | "eagerly" => norte_code_wire::CompactionWhen::Eager,
                        _ => return Err(SlashCommandError::InvalidArguments),
                    };
                    norte_code_wire::CompactionSetting::Trigger { trigger }
                }
                "keep_recent" | "keep-recent" => {
                    let keep_recent = value
                        .parse::<usize>()
                        .map_err(|_| SlashCommandError::InvalidArguments)?;
                    norte_code_wire::CompactionSetting::KeepRecent { keep_recent }
                }
                _ => return Err(SlashCommandError::InvalidArguments),
            };
            Ok(SlashCommand::SetCompaction(setting))
        }
        _ => Err(SlashCommandError::InvalidArguments),
    }
}

/// `/agent` edits an agent's approval rules or one MCP server's state.
fn parse_agent(arguments: &[&str]) -> Result<SlashCommand, SlashCommandError> {
    let (agent, rest) = match arguments {
        [first, rest @ ..] if first.starts_with("--agent=") => (
            first.trim_start_matches("--agent=").to_owned(),
            rest.to_vec(),
        ),
        _ => (String::new(), arguments.to_vec()),
    };
    let change = match rest.as_slice() {
        ["approve", tool] => norte_code_wire::AgentEdit::Approval {
            tool: (*tool).to_owned(),
            allow: true,
            scope: norte_code_wire::RuleScope::Global,
            session: None,
        },
        ["deny", tool] => norte_code_wire::AgentEdit::Approval {
            tool: (*tool).to_owned(),
            allow: false,
            scope: norte_code_wire::RuleScope::Global,
            session: None,
        },
        ["forget", tool] => norte_code_wire::AgentEdit::ForgetApproval {
            tool: (*tool).to_owned(),
            scope: norte_code_wire::RuleScope::Global,
            session: None,
        },
        // The bare form opens the overlay, which lists them and toggles or
        // removes one; the rest edit one server directly.
        ["mcp"] => return Ok(SlashCommand::McpOverlay),
        ["mcp", "remove", server] => norte_code_wire::AgentEdit::Mcp {
            action: norte_code_wire::McpAction::Remove {
                server: (*server).to_owned(),
            },
        },
        ["mcp", server, state] => norte_code_wire::AgentEdit::Mcp {
            action: norte_code_wire::McpAction::SetEnabled {
                server: (*server).to_owned(),
                enabled: match *state {
                    "on" | "true" => true,
                    "off" | "false" => false,
                    _ => return Err(SlashCommandError::InvalidArguments),
                },
            },
        },
        ["mcp", "add", server, command, args @ ..] => norte_code_wire::AgentEdit::Mcp {
            action: norte_code_wire::McpAction::Add {
                server: (*server).to_owned(),
                target: norte_code_wire::McpTarget::Stdio {
                    command: (*command).to_owned(),
                    args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                    env: std::collections::BTreeMap::new(),
                },
                enabled: true,
            },
        },
        ["workspace", state] => norte_code_wire::AgentEdit::Confinement {
            setting: norte_code_wire::ConfinementSetting::WorkspaceOnly {
                workspace_only: parse_switch(state)?,
            },
        },
        ["sandbox", state] => norte_code_wire::AgentEdit::Confinement {
            setting: norte_code_wire::ConfinementSetting::Sandbox {
                sandbox: parse_switch(state)?,
            },
        },
        ["network", state] => norte_code_wire::AgentEdit::Confinement {
            setting: norte_code_wire::ConfinementSetting::SandboxNetwork {
                network: parse_switch(state)?,
            },
        },
        _ => return Err(SlashCommandError::InvalidArguments),
    };
    Ok(SlashCommand::ConfigureAgent { agent, change })
}

/// Reads `on`/`off` (or `true`/`false`).
fn parse_switch(value: &str) -> Result<bool, SlashCommandError> {
    match value {
        "on" | "true" => Ok(true),
        "off" | "false" => Ok(false),
        _ => Err(SlashCommandError::InvalidArguments),
    }
}

fn parse_queue_mode(arguments: &[&str]) -> Result<SlashCommand, SlashCommandError> {
    let [mode] = arguments else {
        return Err(SlashCommandError::InvalidArguments);
    };
    let mode = SendMode::from_label(mode).ok_or(SlashCommandError::InvalidArguments)?;
    Ok(SlashCommand::SetQueueMode(mode))
}

fn parse_new(
    arguments: &[&str],
    models: &[norte_code_wire::ModelInfo],
) -> Result<SlashCommand, SlashCommandError> {
    let selection = match arguments {
        [] => None,
        [provider, model] => {
            if !models
                .iter()
                .any(|candidate| !candidate.deprecated && candidate.provider == *provider)
            {
                return Err(SlashCommandError::UnknownProvider);
            }
            if !models.iter().any(|candidate| {
                !candidate.deprecated
                    && candidate.provider == *provider
                    && candidate.model == *model
            }) {
                return Err(SlashCommandError::UnknownModel);
            }
            Some(crate::client::NewSessionModel {
                provider: (*provider).to_owned(),
                model: (*model).to_owned(),
            })
        }
        _ => return Err(SlashCommandError::InvalidArguments),
    };
    Ok(SlashCommand::New(selection))
}

/// `/models` opens the Models tab; `/models <provider>/<model>` selects one.
///
/// This is the one place the provider and the model are written together, as
/// `provider/model`, so the split is the first slash: a model id may carry
/// slashes of its own (`nvidia/nemotron`), the provider id may not.
fn parse_models(
    arguments: &[&str],
    models: &[norte_code_wire::ModelInfo],
) -> Result<SlashCommand, SlashCommandError> {
    // `delete <provider>` is the Ctrl-D of the Models page: the key, not the
    // model, so it names only the provider.
    if let ["delete", provider] = arguments {
        if !models
            .iter()
            .any(|candidate| candidate.provider == *provider)
        {
            return Err(SlashCommandError::UnknownProvider);
        }
        return Ok(SlashCommand::DeleteKey((*provider).to_owned()));
    }
    let [reference] = arguments else {
        return if arguments.is_empty() {
            Ok(SlashCommand::Models(None))
        } else {
            Err(SlashCommandError::InvalidArguments)
        };
    };
    let (provider, model) = reference
        .split_once('/')
        .ok_or(SlashCommandError::InvalidArguments)?;
    if provider.is_empty() || model.is_empty() {
        return Err(SlashCommandError::InvalidArguments);
    }
    if !models
        .iter()
        .any(|candidate| !candidate.deprecated && candidate.provider == provider)
    {
        return Err(SlashCommandError::UnknownProvider);
    }
    if !models.iter().any(|candidate| {
        !candidate.deprecated && candidate.provider == provider && candidate.model == model
    }) {
        return Err(SlashCommandError::UnknownModel);
    }
    Ok(SlashCommand::Models(Some((
        provider.to_owned(),
        model.to_owned(),
    ))))
}

fn parse_open(
    arguments: &[&str],
    sessions: &[norte_code_wire::SessionSummary],
) -> Result<SlashCommand, SlashCommandError> {
    let [query] = arguments else {
        return Err(SlashCommandError::UnknownSession);
    };
    let session = sessions
        .iter()
        .find(|session| session.session_id == *query)
        .cloned()
        .ok_or(SlashCommandError::UnknownSession)?;
    Ok(SlashCommand::Open(Box::new(session)))
}

fn parse_plugin(
    label: &str,
    arguments: Vec<&str>,
    plugins: &[PluginSummary],
) -> Result<SlashCommand, SlashCommandError> {
    let name = label.strip_prefix('/').unwrap_or_default();
    let command = plugins
        .iter()
        .filter(|plugin| plugin.loaded)
        .flat_map(|plugin| &plugin.commands)
        .find(|command| command.name == name)
        .ok_or(SlashCommandError::UnknownCommand)?;
    if arguments.len() > command.arguments.len()
        || command
            .arguments
            .iter()
            .take(arguments.len())
            .zip(&arguments)
            .any(|(spec, value)| {
                !spec.choices.is_empty() && !spec.choices.iter().any(|choice| choice == value)
            })
        || command
            .arguments
            .iter()
            .skip(arguments.len())
            .any(|argument| argument.required)
    {
        return Err(SlashCommandError::InvalidArguments);
    }
    Ok(SlashCommand::Plugin {
        command: name.to_owned(),
        arguments: arguments.into_iter().map(str::to_owned).collect(),
    })
}

fn parse_reasoning(
    args: &[&str],
    reasoning: Option<&ReasoningInfo>,
) -> Result<SlashCommand, SlashCommandError> {
    if let ["auto"] = args {
        return Ok(SlashCommand::SetReasoning(Reasoning::Automatic));
    }
    let capabilities = reasoning.ok_or(SlashCommandError::UnsupportedEffort)?;
    match args {
        ["off"] if capabilities.can_disable => Ok(SlashCommand::SetReasoning(Reasoning::Disabled)),
        ["off"] => Err(SlashCommandError::CannotDisable),
        ["budget", _] if !capabilities.supports_budget => Err(SlashCommandError::UnsupportedBudget),
        ["budget", value] => {
            let tokens = value
                .parse::<u32>()
                .ok()
                .filter(|tokens| *tokens > 0)
                .ok_or(SlashCommandError::InvalidBudget)?;
            if capabilities.max_budget.is_some_and(|max| tokens > max) {
                return Err(SlashCommandError::BudgetTooLarge);
            }
            Ok(SlashCommand::SetReasoning(Reasoning::Budget { tokens }))
        }
        [value] => {
            let effort =
                ReasoningEffort::parse(value).ok_or(SlashCommandError::UnsupportedEffort)?;
            if !capabilities.supported
                || !capabilities
                    .efforts
                    .iter()
                    .any(|candidate| candidate == effort.label())
            {
                return Err(SlashCommandError::UnsupportedEffort);
            }
            Ok(SlashCommand::SetReasoning(Reasoning::Effort {
                effort: effort.label().to_owned(),
            }))
        }
        _ => Err(SlashCommandError::InvalidArguments),
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/app/input/slash_command.rs"]
mod tests;

#[cfg(test)]
pub(super) use super::slash_suggestions::suggestions;
