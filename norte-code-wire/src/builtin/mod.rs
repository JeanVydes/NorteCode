//! The slash commands of the Norte Code interface, as names.
//!
//! The interface offers them and the plugin registry refuses a plugin that
//! would shadow one. Both sides read this list, so the interface's own enum and
//! the registry cannot disagree about what is taken.

mod slash;

pub use slash::{BUILTIN_SLASH_COMMANDS, SlashCommand};
