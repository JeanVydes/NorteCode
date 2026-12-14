//! The Norte Code terminal interface, built on terminalui.
//!
//! `norte-code-tui` is the client the `norte` binary delegates to. It talks
//! to the raep server and owns the screen: a retained-mode tree of typed
//! views, central focus management, and a strict raep state machine that
//! never pretends to be attached when it is not.

mod app;
mod attachment;
mod chip;
mod client;
mod client_error;
mod clipboard;
mod compact_notice;
mod config;
mod connection_hub;
mod console_log;
mod context;
mod delegation;
mod diff;
mod frame_limiter;
mod history_paging;
mod job_notice;
mod leaderboard;
pub mod lifecycle;
mod metrics;
mod palette;
mod plugin_widgets;
mod private_actions;
mod private_review;
mod process_stats;
mod session_registry;
mod session_state;
mod session_stats;
mod session_tab;
mod session_workspace;
mod shared_telemetry;
mod shell;
mod telemetry;
mod telemetry_series;
mod terminal;
mod theme;
mod tool_kind;
mod tui_error;
mod ui;
mod ui_model;
mod usage_calendar;

pub use session_state::settled_projection::dialogue::run_prompt;
pub use tui_error::TuiError;

#[cfg(test)]
mod test_support;
