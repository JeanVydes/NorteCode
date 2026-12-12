//! The in-process service: it owns the Norte engines, maps the client protocol
//! onto turns, and streams the engine's events back as [`ServerEvent`]s.
//!
//! An engine is cheap and shares the store and blob store, so each turn builds
//! one for the model the session selected. That is what makes a mid-session
//! model switch a change of model rather than a change of session.

mod agent_edit;
mod approvals;
mod auto_turns;
mod background;
mod cancellation;
mod compaction;
mod compaction_mechanism;
mod config_state;
pub(crate) mod configuration;
mod confined_files;
mod confined_runner;
mod construction;
mod context_projection;
mod ephemeral_agent;
mod extension_state;
mod profiles;
mod turn_names;
pub use profiles::ServiceProfiles;
mod data_clear;
mod delegation;
pub use delegation::channel::{DelegationError, DelegationReceiver};
mod delegation_settings;
mod delegator;
mod delegator_protocol;
mod delegator_state;
mod detach;
mod dispatch;
mod effects;
mod environment;
mod inference;
mod job_control;
mod jobs;
mod manage;
mod mapping;
mod mcp;
mod mcp_control;
mod media_wire;
/// Binding between a public model tool and the host turn that admits it.
pub mod model_tools;
mod models;
pub use crate::runtime::reasoning::ReasoningError;
mod plans;
pub use plans::PlanError;
mod history_import;
pub mod pins;
mod plugin_message_interceptor;
mod plugin_message_provenance;
mod plugin_messages;
pub mod plugin_resources;
mod prompt;
mod prompt_revision;
mod sandbox;
mod session_archival;
mod session_artifacts;
mod session_binding_store;
mod session_children;
mod session_cleanup;
mod session_export;
mod session_index;
mod session_lifecycle;
mod session_parts;
mod session_record;
mod session_rewind;
mod session_state;
mod session_stats;
mod session_titles;
mod skill_catalog;
mod skills;
mod steering;
mod subagent_runner;
mod subagent_views;
mod subagents;
mod terminal_boundary;
mod tool_rules;
mod tool_selection;
use tool_selection::ToolSelection;
mod image_read;
pub(crate) mod telemetry_overview;
mod tooling;
mod turn;
mod turn_coordinator;
mod types;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use crate::runtime::{Store, TurnInterceptor};
use crate::tools::TodoState;
use norte::BlobStore;
use norte_code_core::costs::CostRecord;
use norte_code_core::directory::{SessionDirectory, StoredSession};
use tokio::sync::Mutex as AsyncMutex;

use norte_code_config::Config;
#[cfg(test)]
use norte_code_core::catalog::Catalog;
use norte_code_wire::{JobTurnPolicy, ServerEvent, ServerEventKind, SessionKey};

use crate::ServiceError;
use crate::provider::{ModelFactory, ModelSpec};
use crate::telemetry::Telemetry;

use self::session_index::SessionRecord;
use self::steering::{Steered, Steering};
use approvals::ApprovalRules;
use delegator::SharedChildren;
use detach::DetachRegistry;
use effects::EffectJournal;
use jobs::{JobRegistry, job_info};
use mapping::single;
use mcp::McpServers;
use models::resolve_reasoning;
use plans::PlanRepository;
use plugin_messages::PluginMessages;
use tooling::ToolActivity;

pub use approvals::{
    ApprovalDecision, ApprovalEvaluation, ApprovalSource, PendingApproval, RuleScope, ToolStatus,
    TurnRestriction,
};
#[cfg(test)]
use delegation::job_policy_allows_turn;
pub use models::{effective_reasoning, model_list};
#[cfg(test)]
use norte_code_wire::Reasoning;
pub use prompt::PromptSize;
use types::{CANCEL_CLOSE_GRACE, Stats};
pub use types::{EventStream, ImportedHistoryItem, McpServerStatus, ReloadedConfig, SteerOutcome};

/// The Norte Code service.
pub struct Service {
    /// How many inputs may wait for the turn in flight (RFC 12.1:
    /// `limits.max_queued_inputs`, default 8).
    ///
    /// One more is refused with `SessionBusy` (`ERROR SESSION_BUSY` on the
    /// wire) instead of growing `pending_steers` without bound.
    max_queued_inputs: AtomicUsize,
    session_archiver_started: AtomicBool,
    configuration: Arc<configuration::ConfigAuthority>,
    profile_edit: tokio::sync::Mutex<()>,
    /// Plugin message drafts accepted from tool results and waiting to be applied.
    plugin_messages: Arc<PluginMessages>,
    store: Arc<dyn Store>,
    blobs: Arc<dyn BlobStore>,
    factory: Arc<dyn ModelFactory>,
    /// A fixed model for title requests in tests. Production builds the title
    /// model from the session's own spec.
    title_model: Option<Arc<dyn norte::Model>>,
    system_prompt: String,
    subagent_system_prompt: String,
    project_path: Option<PathBuf>,
    project_chars: usize,
    workspace_root: PathBuf,
    todo: Arc<TodoState>,
    /// The children the service has spawned, by parent (RFC 8.2).
    children: SharedChildren,
    /// Service-wide limit shared by every tool registry and parent session.
    subagent_gate: Arc<subagents::Gate>,
    observed_secrets: RwLock<Vec<String>>,
    directory: Arc<dyn SessionDirectory>,
    ledger: Arc<dyn norte_code_core::directory::RequestLedger>,
    effects: Arc<EffectJournal>,
    activity: Arc<ToolActivity>,
    plans: Arc<PlanRepository>,
    sessions: session_index::SessionRegistry,
    /// The steering messages the running turns have not reached.
    steering: Arc<Steering>,
    /// The shell calls running in the background, by job id.
    jobs: Arc<JobRegistry>,
    /// The detach token of the call each session's turn is waiting on.
    detaches: Arc<DetachRegistry>,
    /// The interceptors the host registered, consulted at the safe points of
    /// every turn.
    interceptors: Vec<Arc<dyn TurnInterceptor>>,
    /// The MCP servers that connected, and the tools they published.
    mcp_servers: RwLock<BTreeMap<String, McpServers>>,
    mcp_refresh: tokio::sync::Mutex<()>,
    /// Delegation events outbound to clients (RFC 8.2.10): the RAEP host
    /// subscribes and emits the `CHILD_SESSION_*` frames on the parent's
    /// stream. Events carry no request id (0); the host only reads `kind`
    /// and `session`.
    delegation_events: delegation::channel::Sender,
    delegation_rx: Mutex<Option<DelegationReceiver>>,
    /// Narrow, late-bound ports for shell reports and child operations.
    delegation_ports: delegation::ports::Ports,
    /// The turns jobs and the automatic turn reserved, and what they became.
    auto_turns: auto_turns::AutoTurns,
    /// The one authority over the turn running in each session.
    turns: turn_coordinator::TurnCoordinator,
    /// Per-session job turn policies. Unset sessions use the configured default.
    job_turn_policies: Mutex<HashMap<norte::SessionId, JobTurnPolicy>>,
    /// Serializes child creation against recursive deletion of a session tree.
    session_tree_lock: AsyncMutex<()>,
    /// The request ids handed to auto-turns, so their events are not mistaken
    /// for a client request's.
    auto_request_id: AtomicU64,
    approval_rules: Arc<ApprovalRules>,
    plugin_configuration: std::sync::OnceLock<Arc<dyn plugin_resources::PluginConfigurationHost>>,
    config_path: Mutex<Option<PathBuf>>,
    telemetry: Arc<Telemetry>,
}

/// A child session spawned by a parent session.
///
/// It is the wire's own shape, because the same list is what the host serves
/// over HTTP: a second struct here would be a copy that drifts.
pub use norte_code_wire::ChildSessionSummary;

/// The current state of a child session runner.
///
/// It is the protocol's own closed set, so the runner and the event stream
/// cannot disagree about what a child is doing.
pub type ChildSessionState = norte_code_wire::ChildState;

impl Service {
    pub(super) fn profile_for_session(&self, key: &SessionKey) -> Result<Config, ServiceError> {
        self.profile_for_session_in(key, &self.configuration.active())
    }

    pub(super) fn profile_for_session_in(
        &self,
        key: &SessionKey,
        state: &configuration::RuntimeConfiguration,
    ) -> Result<Config, ServiceError> {
        let (registered, binding) = self
            .sessions
            .read(key, |r| {
                (
                    r.durable.agent_profile.clone(),
                    r.durable.agent_binding.clone(),
                )
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        let profile = match registered {
            Some(id) => state.profile(&id).ok_or(ServiceError::UnknownProfile(id))?,
            None => state.default_profile(),
        };
        match binding {
            Some(b) => Ok(b.resolve(profile)?),
            None => Ok(profile.clone()),
        }
    }

    pub(super) fn session_approval_overlay(
        &self,
        key: Option<&SessionKey>,
    ) -> Result<Option<norte_code_config::ApprovalsConfig>, ServiceError> {
        let Some(key) = key else { return Ok(None) };
        self.sessions
            .read(key, |r| {
                r.durable
                    .agent_binding
                    .as_ref()
                    .and_then(norte_code_config::SessionAgentBinding::approval_overlay)
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))
    }

    /// Measures the static prompt material: the system prompt and the tool
    /// declarations.
    ///
    /// # Errors
    ///
    /// Returns the tool-declaration error when the registry cannot build them.
    pub fn prompt_size(&self) -> Result<PromptSize, ServiceError> {
        // No session: this measures the static material of a prompt about to be
        // built, which is the configuration's list before anything froze it.
        let tool_chars = self
            .tools(None)?
            .specs()
            .iter()
            .map(|spec| serde_json::to_string(spec).map_or(0, |json| json.chars().count()))
            .sum();
        Ok(PromptSize {
            system_chars: self
                .config()
                .system_prompt
                .as_deref()
                .unwrap_or(&self.system_prompt)
                .chars()
                .count(),
            tool_chars,
            project_chars: self.project_chars,
            project_path: self.project_path.clone(),
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/service/plugin_messages.rs"]
mod plugin_messages_tests;
#[cfg(test)]
#[path = "../../tests/unit/service/lib.rs"]
mod tests;
