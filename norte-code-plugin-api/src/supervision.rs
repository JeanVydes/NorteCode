//! Session-bound supervision. The host chooses the namespace, worker authority and quotas.
//! No credential, session selector, shell command, tool policy or network endpoint is accepted.
use crate::ExtensionError;
pub use norte_code_wire::plugin_state::WorkOutput;
use norte_code_wire::{JobState, SessionKey};

/// A plugin-chosen retry key. Its authority exists only within this plugin's session.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct WorkKey(String);
impl WorkKey {
    /// Validate a bounded ASCII key suitable for persistence; never a filesystem path.
    ///
    /// # Errors
    /// Empty, long and non-identifier keys are invalid.
    pub fn new(value: impl Into<String>) -> Result<Self, ExtensionError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(ExtensionError::Invalid);
        }
        Ok(Self(value))
    }
    /// The plugin's own label, not a global job ID or a grant.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Operator catalogue reference; never a task, route, or authorization.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecipeId(WorkKey);
impl RecipeId {
    /// Parse a bounded identifier, without resolving an operator definition.
    ///
    /// # Errors
    /// Returns an error when the identifier does not satisfy the work-key grammar.
    pub fn new(value: impl Into<String>) -> Result<Self, ExtensionError> {
        WorkKey::new(value).map(Self)
    }
    /// Exact key for lookup in the trusted catalogue.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Durable admission is not evidence of execution or successful completion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FixedReceipt {
    /// Newly accepted into the supervisor with an original, revocable authorization.
    Queued,
    /// Existing waiting row; does not grant a fresh wake or retry.
    RecordedWaiting,
    /// Previously claimed with no durable terminal; must not automatically dispatch again.
    ClaimedUnsettled,
    /// Previously observed durable terminal.
    Settled(JobState),
}

/// What an authorized completion should do; never implicitly hands the child a controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionDelivery {
    /// Keep the outcome available to an authorized consumer without disturbing the parent.
    Collect,
    /// Upon completion, submit one correlated notification through ordinary parent admission.
    NotifyParent,
}

/// A single task in an explicitly configured child profile. The host validates delegated targets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChildWork {
    key: WorkKey,
    profile: String,
    task: String,
    delivery: CompletionDelivery,
}
impl ChildWork {
    /// Construct a bounded request, not authority to execute it.
    ///
    /// # Errors
    /// Blank or excessive profile/task values are invalid.
    pub fn new(
        key: WorkKey,
        profile: String,
        task: String,
        delivery: CompletionDelivery,
    ) -> Result<Self, ExtensionError> {
        if profile.trim().is_empty()
            || profile.len() > 128
            || task.trim().is_empty()
            || task.len() > 16 * 1024
        {
            return Err(ExtensionError::Invalid);
        }
        Ok(Self {
            key,
            profile,
            task,
            delivery,
        })
    }
    /// Retry key, scoped by the host.
    #[must_use]
    pub fn key(&self) -> &WorkKey {
        &self.key
    }
    /// Requested operator-defined profile; no inline executable or permissions.
    #[must_use]
    pub fn profile(&self) -> &str {
        &self.profile
    }
    /// User-visible task, not system instructions.
    #[must_use]
    pub fn task(&self) -> &str {
        &self.task
    }
    /// Which completion behavior was requested.
    #[must_use]
    pub fn delivery(&self) -> CompletionDelivery {
        self.delivery
    }
}

/// A retryable, text-only follow-up. Its identity is local to one admitted child work item.
pub struct WorkMessage {
    id: WorkKey,
    text: String,
}
impl WorkMessage {
    /// Validate the user-role input; no controller, system prompt or tool settings are accepted.
    ///
    /// # Errors
    /// Rejects blank text or more than 16 KiB.
    pub fn new(id: WorkKey, text: String) -> Result<Self, ExtensionError> {
        if text.trim().is_empty() || text.len() > 16 * 1024 {
            return Err(ExtensionError::Invalid);
        }
        Ok(Self { id, text })
    }
    /// Immutable retry key scoped to this child.
    #[must_use]
    pub fn id(&self) -> &WorkKey {
        &self.id
    }
    /// Exact text whose digest is checked on retry.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// Public result for an already-authorized job. Text is not implicitly readable.
#[derive(Clone, Debug)]
pub struct WorkReceipt {
    /// The opaque plugin-local idempotency key.
    pub key: WorkKey,
    /// The existing host/RAEP state, never a second lifecycle enum.
    pub state: JobState,
    /// A linked child if actually registered. A reference grants no access to its history.
    pub child: Option<SessionKey>,
}

/// Ports bound to this principal, generation, plugin and parent by the host.
#[async_trait::async_trait]
pub trait SupervisedJobs: Send + Sync {
    /// Submit once per key and immutable specification; conflicting uses do not start another worker.
    async fn submit(&self, work: ChildWork) -> Result<WorkReceipt, ExtensionError>;
    /// List up to 16 claimed keys in lexical order, exclusively after the supplied key.
    /// A claim is not evidence of liveness. A full page can be continued with its last key.
    async fn keys(&self, _after: Option<&WorkKey>) -> Result<Vec<WorkKey>, ExtensionError> {
        Err(ExtensionError::Denied)
    }
    /// Inspect only work of this namespace, without creating or reactivating it.
    async fn status(&self, key: &WorkKey) -> Result<Option<WorkReceipt>, ExtensionError>;
    /// Read a separately granted immutable success output. `None` does not imply permission to inspect a child.
    async fn result(&self, _key: &WorkKey) -> Result<Option<WorkOutput>, ExtensionError> {
        Err(ExtensionError::Denied)
    }
    /// Durably admit a follow-up to the owned child FIFO. A replay of the same ID and text
    /// returns the same admission, not a second delivery. Success does not attest execution.
    async fn message(&self, _key: &WorkKey, _message: WorkMessage) -> Result<(), ExtensionError> {
        Err(ExtensionError::Denied)
    }
    /// Request cancellation through the existing supervisor; not a client-facing cancel token.
    async fn cancel(&self, key: &WorkKey) -> Result<WorkReceipt, ExtensionError>;
}

/// Data available to a scheduler policy for one candidate, not authority to run it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadyWork {
    /// Host-authorized priority class (larger is higher).
    pub priority: u8,
    /// Host admission sequence; smaller means earlier (ties resolve by input order).
    pub admitted: u64,
    /// Number of scheduling rounds the candidate has already waited.
    pub waited: u32,
}

/// A pure ordering contribution: selects an index into this snapshot, never a foreign job.
pub trait WorkOrdering: Send + Sync {
    /// Select one eligible candidate. The host revalidates the choice, grants and capacity.
    fn choose(&self, ready: &[ReadyWork]) -> Option<usize>;
}
