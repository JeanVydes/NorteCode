use serde::{Deserialize, Serialize};

/// One slash command the Norte Code interface offers.
///
/// A closed set: a name here is reserved for the interface, and a plugin that
/// registers it is refused. The interface parses its own presentation around
/// it; this is only the vocabulary both sides share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SlashCommand {
    /// Manage the installed plugins.
    Plugin,
    /// Show and change the host connection.
    Host,
    /// Delete every stored session and operational row.
    ClearData,
    /// Choose the theme.
    Theme,
    /// Choose how a diff is drawn.
    Diff,
    /// Where the rail sits.
    Rail,
    /// How much of a tool call is shown.
    ToolVerbosity,
    /// Whether consecutive tool calls are grouped.
    ToolGrouping,
    /// Whether tool output starts expanded.
    ToolOutputExpand,
    /// How many dots a chart uses.
    ChartsDensity,
    /// The chart ramp's contrast.
    ChartsContrast,
    /// The chart dot size.
    ChartsDotSize,
    /// List and review the session's plans.
    Plans,
    /// List the session's files.
    Artifacts,
    /// Change model or reasoning.
    Agent,
    /// Compact the conversation.
    Compact,
    /// Start a new session.
    New,
    /// List or switch models.
    Models,
    /// Open a stored session.
    Open,
    /// Set the reasoning level.
    Reasoning,
    /// What happens to a message typed mid-turn.
    Queue,
    /// Show engine and prompt diagnostics.
    Debug,
}

/// Every built-in command, in the order the interface lists them.
pub const BUILTIN_SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand::Plugin,
    SlashCommand::Host,
    SlashCommand::ClearData,
    SlashCommand::Theme,
    SlashCommand::Diff,
    SlashCommand::Rail,
    SlashCommand::ToolVerbosity,
    SlashCommand::ToolGrouping,
    SlashCommand::ToolOutputExpand,
    SlashCommand::ChartsDensity,
    SlashCommand::ChartsContrast,
    SlashCommand::ChartsDotSize,
    SlashCommand::Plans,
    SlashCommand::Artifacts,
    SlashCommand::Agent,
    SlashCommand::Compact,
    SlashCommand::New,
    SlashCommand::Models,
    SlashCommand::Open,
    SlashCommand::Reasoning,
    SlashCommand::Queue,
    SlashCommand::Debug,
];

impl SlashCommand {
    /// The name without its leading slash.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::Host => "host",
            Self::ClearData => "clear-data",
            Self::Theme => "theme",
            Self::Diff => "diff",
            Self::Rail => "rail",
            Self::ToolVerbosity => "tool-verbosity",
            Self::ToolGrouping => "tool-grouping",
            Self::ToolOutputExpand => "tool-output-expand",
            Self::ChartsDensity => "charts-density",
            Self::ChartsContrast => "charts-contrast",
            Self::ChartsDotSize => "charts-dot-size",
            Self::Plans => "plans",
            Self::Artifacts => "artifacts",
            Self::Agent => "agent",
            Self::Compact => "compact",
            Self::New => "new",
            Self::Models => "models",
            Self::Open => "open",
            Self::Reasoning => "reasoning",
            Self::Queue => "queue",
            Self::Debug => "debug",
        }
    }

    /// Whether `name`, without its leading slash, is a built-in command.
    #[must_use]
    pub fn is_reserved(name: &str) -> bool {
        BUILTIN_SLASH_COMMANDS
            .iter()
            .any(|command| command.slug() == name)
    }
}
