//! Plugin identity, validation, and offerings.

use serde::{Deserialize, Serialize};
use std::fmt;

/// The name a loaded plugin reports to the host.
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct PluginId(String);

impl PluginId {
    /// Wraps a plugin name.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The name as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why the host did not inject a message a plugin requested.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginMessageRejection {
    /// Plugin messages are switched off globally.
    Disabled,
    /// The named plugin has no permission to ask for messages.
    PluginNotAllowed,
    /// The draft carried media while media is switched off.
    MediaNotAllowed,
    /// The draft was larger than the configured byte cap.
    TooLarge,
    /// The model does not accept one of the draft's modalities.
    UnsupportedModality,
    /// The turn already injected its allowed number of plugin messages.
    LimitReached,
    /// The reserved envelope could not be read.
    InvalidEnvelope,
}

impl PluginMessageRejection {
    /// A short reason for host-side display.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "plugin messages are disabled",
            Self::PluginNotAllowed => "the plugin has no message permission",
            Self::MediaNotAllowed => "media is not allowed in plugin messages",
            Self::TooLarge => "the plugin message is too large",
            Self::UnsupportedModality => "the model does not accept the message parts",
            Self::LimitReached => "the turn reached its plugin message limit",
            Self::InvalidEnvelope => "the plugin returned an invalid host envelope",
        }
    }
}

/// Metadata for one plugin managed by the remote host.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginInfo {
    /// Plugin name or installed library stem.
    pub name: String,
    /// Whether the plugin is enabled for the next host start.
    pub enabled: bool,
    /// Whether the host currently loaded it successfully.
    pub loaded: bool,
    /// Why loading failed, when it did; empty when it loaded or never tried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_error: Option<String>,
    /// The repository it was installed from, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The workspace package installed from that source, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// The names of the tools this plugin declared.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Slash commands this loaded plugin registered.
    #[serde(default)]
    pub commands: Vec<PluginCommandInfo>,
    /// Widget declarations clients may choose to display.
    #[serde(default)]
    pub widgets: Vec<crate::plugin_widgets::WidgetRegistration>,
}

/// Client-visible metadata for one plugin slash command.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCommandInfo {
    /// Command name without its leading slash.
    pub name: String,
    /// Short description shown in autocomplete.
    pub description: String,
    /// Arguments in command order.
    #[serde(default)]
    pub arguments: Vec<PluginCommandArgumentInfo>,
}

/// Client-visible metadata and completions for one plugin command argument.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCommandArgumentInfo {
    /// Argument name shown in help.
    pub name: String,
    /// Short explanation shown in help.
    pub description: String,
    /// Whether a value must be provided.
    pub required: bool,
    /// Closed choices, or an empty list for free text.
    #[serde(default)]
    pub choices: Vec<String>,
}
