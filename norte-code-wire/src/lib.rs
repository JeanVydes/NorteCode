//! The shapes that travel on the Norte Code wire.
//!
//! Every client decodes the same JSON: the terminal, the browser and the SDK.
//! Keeping the shapes in one crate — with no socket, no database and no
//! runtime — is what stops each of them from growing its own copy of
//! `JobState`, of `SessionSummary`, or of the event enum, and from disagreeing
//! about a state the moment the server adds one.
//!
//! What lives here is *only* the data: serde derives, defaults, and the closed
//! sets the protocol is made of. The server's own machinery (store, config,
//! catalog files) stays in `norte-code-core`.

pub mod approval;
pub mod artifact;
pub mod builtin;
pub mod canonical_payloads;
pub mod catalog;
pub mod context_projection;
pub mod document;
mod domain_identity;
pub use domain_identity::{
    ControlRole, DomainIdentifierError, PresentationTicket, PublicTurnId, ToolSideEffects,
};
mod frame_extension;
pub use frame_extension::{FrameExtension, set_runtime_turn};
pub mod event;
pub mod events;
pub mod imported_from;
pub mod overrides;
pub mod overview;
pub mod payload;
pub mod request_query;
pub mod request_row;
pub mod resource;
pub mod types;
pub mod usage;
pub mod wire;

pub use artifact::*;
pub use event::*;
pub use events::*;
pub use imported_from::*;
pub use overview::*;
pub use payload::*;
pub use request_query::{Filter, Match, Order, RequestQuery};
pub use request_row::{ErrorKind, FinishReason};
pub use resource::*;
pub use types::*;
pub use wire::*;

/// Plugin widget transport types.
pub mod plugin_action;
pub mod plugin_manifest;
pub mod plugin_state;
pub mod plugin_widgets;
pub use canonical_payloads::*;
