//! The shapes the host answers with.

use serde::Deserialize;

use norte_code_wire::{CatalogModelInfo, CatalogProviderInfo, McpFailure, McpInfo, SkillInfo};

/// The editable catalogue as the host returns it.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CatalogDetail {
    /// One entry per provider, file and plugin alike.
    #[serde(default)]
    pub providers: Vec<CatalogProviderInfo>,
    /// One entry per model.
    #[serde(default)]
    pub models: Vec<CatalogModelInfo>,
}

/// What the server says about itself.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ServerInfo {
    /// The server's own version.
    #[serde(default)]
    pub server_version: String,
    /// The protocol it speaks.
    #[serde(default)]
    pub protocol: Option<ProtocolInfo>,
    /// What it can do.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// The extension frames it accepts.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// The bounds it advertises.
    #[serde(default)]
    pub limits: ServerLimits,
    /// The agent a client gets when it names none.
    #[serde(default)]
    pub default_agent: String,
}

/// The protocol identity.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProtocolInfo {
    /// Its name.
    #[serde(default)]
    pub name: String,
    /// Its version.
    #[serde(default)]
    pub version: String,
}

/// The bounds the server advertises.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ServerLimits {
    /// Largest frame accepted.
    #[serde(rename = "max_frame_bytes")]
    pub frame_bytes: Option<u64>,
    /// Largest number of concurrent jobs.
    #[serde(rename = "max_concurrent_jobs")]
    pub concurrent_jobs: Option<u64>,
    /// Largest artifact accepted.
    #[serde(rename = "max_artifact_bytes")]
    pub artifact_bytes: Option<u64>,
    /// Largest prompt accepted.
    #[serde(rename = "max_prompt_bytes")]
    pub prompt_bytes: Option<u64>,
}

/// A health probe status.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    /// The process is up.
    Live,
    /// It can serve.
    Ready,
}

/// The liveness answer.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Liveness {
    /// The status.
    pub status: HealthStatus,
}

/// The readiness answer.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Readiness {
    /// The status.
    pub status: HealthStatus,
    /// The default agent.
    pub agent_id: String,
    /// How many agents are configured.
    pub agents: usize,
    /// Whether replay is on.
    pub replay: bool,
    /// Whether artifacts are on.
    pub artifacts: bool,
    /// The connection bounds.
    pub limits: norte_code_wire::ReadinessLimits,
}

/// One installed plugin.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct PluginSummary {
    /// Its name.
    #[serde(default)]
    pub name: String,
    /// Whether it is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Whether it loaded.
    #[serde(default)]
    pub loaded: bool,
    /// Why loading failed, when it did.
    #[serde(default)]
    pub load_error: Option<String>,
    /// The repository it was installed from, when recorded.
    #[serde(default)]
    pub source: Option<String>,
    /// The workspace package installed from that source, when recorded.
    #[serde(default)]
    pub package: Option<String>,
    /// The names of the tools this plugin declared.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Slash commands this plugin registered.
    #[serde(default)]
    pub commands: Vec<norte_code_wire::PluginCommandInfo>,
    /// Widget declarations clients may choose to display.
    #[serde(default)]
    pub widgets: Vec<norte_code_wire::plugin_widgets::WidgetRegistration>,
}

/// The result of a plugin operation.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct PluginChange {
    /// What happened.
    #[serde(default)]
    pub operation: String,
    /// Which plugin.
    #[serde(default)]
    pub name: String,
}

/// The installed skills and what was skipped.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct SkillCatalog {
    /// One entry per valid skill.
    #[serde(default)]
    pub skills: Vec<SkillInfo>,
    /// Skills that were skipped, with the reason.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// One tool rule.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct ToolRule {
    /// The tool's name.
    #[serde(default)]
    pub name: String,
    /// Whether it may run.
    #[serde(default)]
    pub allowed: bool,
    /// Where the rule applies.
    #[serde(default)]
    pub scope: String,
}

/// The MCP servers and the ones that failed.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct McpCatalog {
    /// Connected servers.
    #[serde(default)]
    pub servers: Vec<McpInfo>,
    /// Servers that failed to start.
    #[serde(default)]
    pub failures: Vec<McpFailure>,
}

/// The provider-reported cost totals.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct CostReport {
    /// The total, when the provider reported one.
    #[serde(default)]
    pub total_usd: Option<f64>,
    /// How many requests are in the total.
    #[serde(default)]
    pub requests: u64,
}

use std::collections::BTreeMap;

/// The preview the host answers with before an import is committed.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ImportPreview {
    /// The id of the preview, used to commit it.
    pub import_id: String,
    /// The version of the bundle format.
    #[serde(default)]
    pub bundle_version: String,
    /// How many sessions the bundle carries.
    #[serde(default)]
    pub sessions: usize,
    /// When the preview stops being valid.
    #[serde(default)]
    pub expires_at: i64,
    /// The warnings the host attached to the preview.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// The answer to a committed import.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ImportedSession {
    /// The new session's id.
    pub session_id: String,
    /// How the old ids map to the new ones.
    #[serde(default)]
    pub id_map: BTreeMap<String, String>,
    /// The warnings the host attached to the result.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Usage and context totals cached from a remote session.
#[derive(Clone, Debug)]
pub struct RemoteSessionStats {
    /// Total input tokens reported by the host.
    pub input_tokens: u64,
    /// Total output tokens reported by the host.
    pub output_tokens: u64,
    /// Total provider cache-read tokens.
    pub cache_read_tokens: u64,
    /// Total provider cache-write tokens.
    pub cache_write_tokens: u64,
    /// Total provider-reported cost.
    pub cost_usd: f64,
    /// Number of reported requests.
    pub requests: u64,
    /// Context tokens in the latest request.
    pub context_used: u64,
    /// Declared context window, when available.
    pub context_window: Option<u64>,
}

/// The query of a telemetry read.
#[derive(Clone, Copy, Debug, Default)]
pub struct TelemetryQuery<'a> {
    /// Only the rows of this session, when named.
    pub session: Option<&'a str>,
}

/// The query of the computed telemetry overview.
#[derive(Clone, Copy, Debug, Default)]
pub struct OverviewQuery<'a> {
    /// How far back to look; `None` is the server default (a week).
    pub window: Option<norte_code_wire::TelemetryWindow>,
    /// How many recent requests to include; `None` is the server default.
    pub recent: Option<usize>,
    /// Kept for symmetry with the raw query.
    pub session: Option<&'a str>,
}
