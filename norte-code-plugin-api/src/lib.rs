//! Typed shapes shared by plugin tools and the agent host.
//!
//! The envelope lives here so neither side hand-builds JSON inside a tool
//! result. Norte keeps no knowledge of it.

#![forbid(unsafe_code)]

pub mod context_projection;
mod contribution;
mod host_effects;
pub mod inference_policy;
pub mod retention;
mod session;
mod session_tool;
pub mod supervision;
pub mod tool_gate;
mod user_message_draft;

pub use contribution::{
    ActionContribution, ActionOffer, ActionOutput, CommandArgument, CommandName,
    CommandRegistrationError, CommandSpec, SessionExtension,
};
pub use norte_code_wire::plugin_manifest::{
    AnchoredPrompt, ContributionKind, PluginCapability, PluginManifest, PromptAnchor,
    PromptFragment, SUMMARY_STRATEGY,
};
pub use norte_code_wire::plugin_state::{StateSnapshot, StateValue};
pub use norte_code_wire::{
    HistoryContentDetails, HistoryContentPayload, HistoryItemKind, HistoryItemPayload,
    HistoryWindowCursor, HistoryWindowOutcome, HistoryWindowReply, MessageRole, PluginId,
};
pub use session::{
    ExtensionError, ObservationKind, SessionAction, SessionObservation, SessionOperations,
};

pub use session_tool::{SessionToolContribution, SessionToolText, TypedSessionTool};

pub use host_effects::{HOST_EFFECTS_KEY, HostEffects};
pub use user_message_draft::UserMessageDraft;

#[cfg(test)]
#[path = "../tests/unit/host_effects.rs"]
mod host_effects_tests;
#[cfg(test)]
#[path = "../tests/unit/user_message_draft.rs"]
mod user_message_draft_tests;
