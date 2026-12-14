//! One logical root, committed with its initial graph, owner and creation receipt.
use super::StoredSession;
use norte_code_wire::SessionKey;

/// Authenticated request identity supplied by the host; never a bearer credential.
pub struct SessionCreation {
    /// Exact, authenticated owner.
    pub issuer: String,
    /// Profile authorized by the host for this root.
    pub profile: String,
    /// Stable caller-selected operation identifier.
    pub invocation: String,
    /// Digest of the canonical request, excluding transport framing.
    pub fingerprint: [u8; 32],
}

/// A completed creation or an exact retry. Neither is an attachment grant.
pub enum SessionCreationResult {
    /// The supplied root was durably inserted.
    Created,
    /// The original logical key. The candidate graph was not inserted.
    Existing(SessionKey),
}

/// Failure to create or identify a single owned root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CreateSessionError {
    /// The invocation already names different input.
    #[error("session creation conflict")]
    Conflict,
    /// Invalid identity, configuration or authority.
    #[error("session creation denied")]
    Denied,
    /// A write or publication could have occurred. Never assume a fresh operation is safe.
    #[error("session creation outcome unknown")]
    OutcomeUnknown,
    /// A bounded host resource is exhausted.
    #[error("session creation capacity exhausted")]
    Capacity,
}

/// Storage capable of all-or-nothing root creation. Not implemented via sequential
/// calls to the independent graph, directory and ownership ports.
#[async_trait::async_trait]
pub trait SessionCreationStore: Send + Sync {
    /// Compare and commit the logical row, initial graph, owner and receipt together.
    /// Exact retries return the original logical key and discard the proposed root.
    ///
    /// # Errors
    /// Reject conflicting requests and unknown or inconsistent stored outcomes.
    async fn create_owned_session(
        &self,
        creation: &SessionCreation,
        session: &StoredSession,
        graph: crate::Commit,
    ) -> Result<SessionCreationResult, CreateSessionError>;
}
