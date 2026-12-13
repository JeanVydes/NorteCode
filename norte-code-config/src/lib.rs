//! Norte Code's configuration: typed values, the files they come from, and
//! the credentials that unlock providers.
//!
//! Every setting is parsed and validated once into a typed struct, and the
//! runtime receives the value rather than re-reading a file or an environment
//! variable. It sits below the agent and the RAEP adapter because both need to
//! name the same configuration without depending on each other.

#![forbid(unsafe_code)]

pub mod cli_runtime;
pub mod config;
pub mod keys;

pub use config::*;
