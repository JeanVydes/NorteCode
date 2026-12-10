//! The Norte Code service.
//!
//! Owns the Norte engines, the agent loop, policies, layers, the session
//! manager, compaction and project instructions. The API is async: a client
//! submits [`norte_code_core`] requests and receives a stream of events.
//! It is transport-agnostic; v1 ships only the in-process tokio transport.

#![forbid(unsafe_code)]

pub mod error;
mod plugin_artifact;
pub mod provider;
pub mod runtime;
pub mod service;
pub mod skills;
pub mod telemetry;
pub mod tools;

pub use error::ServiceError;
pub use norte_code_prompts::{
    DEFAULT_SUBAGENT_SYSTEM as DEFAULT_SUBAGENT_SYSTEM_PROMPT,
    DEFAULT_SYSTEM as DEFAULT_SYSTEM_PROMPT,
};
pub use provider::{ModelFactory, ModelSpec, VendorModels};
pub use service::{
    EventStream, PromptSize, RuleScope, Service, SteerOutcome, ToolStatus, effective_reasoning,
    model_list,
};
pub use service::{PlanError, ReasoningError};
