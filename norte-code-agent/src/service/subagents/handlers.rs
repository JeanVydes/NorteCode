//! Host-side implementations of the typed child commands, grouped by operation.

mod inspect;
mod lifecycle;
mod management;
mod messaging;
mod wait;

#[cfg(test)]
#[path = "../../../tests/unit/service/subagents/subagents_tools.rs"]
mod validation_tests;
