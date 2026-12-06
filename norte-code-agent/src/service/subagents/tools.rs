//! The delegation tools, grouped by the work they perform.

mod inspect;
mod lifecycle;
mod management;
mod messaging;

pub(crate) use inspect::InspectAgent;
pub(crate) use lifecycle::{DeleteAgent, StopAgent, WaitAgent};
pub(crate) use management::{AskDelegator, ListAgents};
pub(crate) use messaging::MessageAgent;

#[cfg(test)]
#[path = "../../../tests/unit/service/subagents/subagents_tools.rs"]
mod validation_tests;
