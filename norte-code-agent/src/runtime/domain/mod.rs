//! The runtime's durable data model: the document that exports a session.
//!
//! The session, the branch graph and the commit live in
//! [`norte_code_protocol`](norte_code_protocol), the one owner of the durable
//! shapes; they are re-exported by [`crate::runtime`]. What is here is the
//! portable document, which exists because there is a turn loop: a provider
//! receives a `ModelRequest`, the conversation as a list of messages, and never
//! sees a branch head, a version, a phase or a grant.

/// The portable document used by export and import.
pub mod conversation;
