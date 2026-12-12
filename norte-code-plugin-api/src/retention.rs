//! Metadata-only nomination for an already-admitted synchronous compaction.
/// Exclusive retention nomination, independent from the summary instruction and trigger.
pub const STRATEGY: &str = "context.retention";
/// Rows offered in chronological order. Tokens are valid only in this synchronous call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// Index in the exact invocation's bounded list, not a durable row or session selector.
    pub ticket: u8,
    /// Serialized size of the plain user-role input; no text or hidden data is exposed.
    pub encoded_bytes: u16,
}
/// A nomination cannot change mandatory retention, write a graph or invoke a model.
pub trait RetentionPolicy: Send + Sync {
    /// Nominate one offered ticket, or no extra row. Unknown tickets abort compaction.
    fn nominate(&self, candidates: &[Candidate]) -> Option<u8>;
}
