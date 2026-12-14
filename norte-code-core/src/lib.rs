//! Domain contracts, ports and shared adapters for Norte Code.
//!
//! These are the shapes every side of Norte Code agrees on without compiling
//! an agent: the conversation-graph contracts a store implements, the
//! upload and request-ledger ports, the cost ledger, the configuration the host
//! parses once, and the catalogue it loads. The client wire lives in
//! `norte-code-wire`; the tools and skill machinery live with the agent that
//! runs them.

#![forbid(unsafe_code)]

pub mod agent_commands;
pub mod catalog;
pub mod context_projection;
pub mod costs;
pub mod directory;
pub mod extension_state;
pub mod offload;
pub mod pending_model;

pub mod request_query;
pub mod request_query_memory;
pub mod request_record;
pub mod session_stats;
pub mod steered;
pub mod store;
pub mod supervised_work;
pub mod time;
pub mod tool_selection;
pub mod uploads;

pub use agent_commands::AgentCommand;
pub use store::*;

#[cfg(test)]
#[path = "../tests/unit/src.rs"]
mod tests;
