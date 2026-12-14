//! Portable action declarations shared by in-process, external and application distributions.
use crate::{PluginManifest, SessionAction};
use std::sync::Arc;

/// A validated, globally unique slash-command name without the leading `/`.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CommandName(String);

impl CommandName {
    /// Creates a lower-case command name made of words separated by `-`.
    ///
    /// # Errors
    ///
    /// Returns [`CommandRegistrationError::InvalidName`] when the name is
    /// empty, too long, or contains characters outside that format.
    pub fn new(value: impl Into<String>) -> Result<Self, CommandRegistrationError> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= 48
            && value
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            && value
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && value
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric);
        if valid {
            Ok(Self(value))
        } else {
            Err(CommandRegistrationError::InvalidName(value))
        }
    }

    /// The spelling used in the composer, without `/`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One argument accepted by a plugin command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandArgument {
    /// Argument name shown in help and completion.
    pub name: String,
    /// Short explanation shown in help.
    pub description: String,
    /// Whether the argument must be supplied.
    pub required: bool,
    /// Closed values offered for completion and validation; empty means free text.
    pub choices: Vec<String>,
}

/// A plugin command and its typed argument hints.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandSpec {
    /// Globally unique command name.
    pub name: CommandName,
    /// Short description shown in the floating menu.
    pub description: String,
    /// Arguments in the order they are parsed.
    pub arguments: Vec<CommandArgument>,
}

/// Registry conflict or invalid command declaration.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CommandRegistrationError {
    /// The command name does not follow the lower-case name rules.
    #[error("invalid slash command name `{0}`")]
    InvalidName(String),
    /// A built-in command already owns this name.
    #[error("`/{0}` is reserved by Norte Code")]
    Reserved(String),
    /// Another plugin already registered this command name.
    #[error("slash command `/{0}` is already registered")]
    Duplicate(String),
    /// The plugin did not provide a usable description or argument layout.
    #[error("slash command `/{command}` has an invalid definition: {reason}")]
    InvalidDefinition {
        /// The command name.
        command: String,
        /// What made the definition invalid.
        reason: String,
    },
}

/// A contribution pairs its named public contract with the implementing action.
pub struct ActionContribution {
    /// Typed command and argument metadata.
    pub command: CommandSpec,
    /// Code receiving the invocation's bounded capabilities.
    pub action: Arc<dyn SessionAction>,
}

/// Source-level extension contract, independent of loading/packaging decisions.
pub trait SessionExtension: Send + Sync {
    /// Manifest for this owner. Capability declarations never grant authority.
    fn manifest(&self) -> PluginManifest;
    /// Declarative actions provided by this implementation.
    fn actions(&self) -> Vec<ActionContribution>;
    /// Declare typed functions offered to models under the active profile's grant.
    ///
    /// # Errors
    /// Invalid tool declarations prevent the candidate from being registered.
    fn session_tools(&self) -> Result<Vec<crate::SessionToolContribution>, crate::ExtensionError> {
        Ok(Vec::new())
    }
    /// Optional metadata-only gate which can restrict, never authorize, a registered tool.
    fn tool_gate(&self) -> Option<Arc<dyn crate::tool_gate::ToolChoiceGate>> {
        None
    }
    /// Metadata-only extra-row nomination for an admitted compaction.
    fn retention_policy(&self) -> Option<Arc<dyn crate::retention::RetentionPolicy>> {
        None
    }
    /// A data-only automatic strategy. The host binds its session and bounds.
    fn context_strategy(&self) -> Option<Arc<dyn crate::context_projection::ContextStrategy>> {
        None
    }
    /// Inference layers require full-request authority, independent of scoped context strategies.
    fn inference_layer(&self) -> Option<Arc<dyn norte::Layer>> {
        None
    }
    /// A data-only policy; cannot invoke a model or read session history.
    fn inference_policy(&self) -> Option<Arc<dyn crate::inference_policy::InferencePolicy>> {
        None
    }
    /// Optionally order candidates that already passed host admission.
    fn work_ordering(&self) -> Option<Arc<dyn crate::supervision::WorkOrdering>> {
        None
    }
}

/// Suggested target in the current plugin's registered actions. The host resolves ownership
/// and parameters, then replaces this with an opaque, controller-bound presentation ticket.
pub struct ActionOffer {
    /// Label displayed before any action is taken.
    pub label: String,
    /// Registered command owned by the responding plugin.
    pub command: CommandName,
    /// Values validated against that command's declaration.
    pub arguments: Vec<String>,
}

/// Text fallback and optional typed content produced by a scoped action.
#[derive(Default)]
pub struct ActionOutput {
    /// Response for legacy clients and plain-text interfaces.
    pub message: String,
    /// Declarative client-independent presentation (no callbacks).
    pub view: Option<norte_code_wire::plugin_widgets::WidgetView>,
    /// Optional actions; the host does not trust or execute these automatically.
    pub actions: Vec<ActionOffer>,
}
