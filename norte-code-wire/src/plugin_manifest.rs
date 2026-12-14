//! Portable plugin declarations. A declaration requests authority; it never grants it.
use crate::PluginId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod resolution;
pub use resolution::{CompositionError, ResolvedPlugins, resolve};

/// This manifest interface revision is independent of the native library ABI.
pub const PLUGIN_MANIFEST_VERSION: u32 = 1;
/// Largest candidate set accepted by online and offline composition.
pub const MAX_PLUGIN_MANIFESTS: usize = 256;

/// Operation a plugin declares and the host can separately authorize for one session.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginCapability {
    /// Read bounded pages of the public transcript, not raw model history.
    ReadHistory,
    /// Read bounded, visible and correlated effective-context slots.
    ReadContext,
    /// Atomically activate a request-only checkpoint after revalidation.
    ActivateContext,
    /// Generate ephemeral effective-context changes at authorized request boundaries.
    TransformContext,
    /// Observe bounded, content-free session notifications.
    ObserveSession,
    /// Read state within the plugin's own logical session namespace.
    ReadState,
    /// Conditionally write state within that namespace.
    WriteState,
    /// Offer and run a model-facing function in the admitted turn.
    RunSessionTool,
    /// Restrict a tool offer and its dispatch using only registration metadata.
    RestrictTools,
    /// Restrict discovered skills using their declared tool requirements.
    RestrictSkills,
    /// Submit or control supervised work within the invoking parent session.
    SuperviseJobs,
    /// Read only the bounded successful answer of a job in this plugin's protected namespace.
    ReadWorkResult,
    /// See full prepared inference requests and narrow an explicitly granted request.
    ApplyInferenceLayer,
    /// Propose routing, recovery and acceptance decisions from bounded metadata only.
    EvaluateInference,
    /// Choose only among model IDs approved for this profile and its existing provider.
    SelectInferenceRoute,
    /// Submit bounded follow-ups only to children owned by this plugin in the bound parent.
    MessageChildWork,
    /// Append static user-role guidance to prepared requests; no history or model access.
    ContributePrompt,
    /// Compose user-role task guidance from public interaction milestones, without reading content.
    ComposeTurnPrompt,
    /// Supply a literal user-role instruction only to the synchronous summary inference.
    GuideCompactionSummary,
    /// Nominate an existing plain input to retain alongside protected compaction context.
    SelectCompactionRetention,
    /// Queue a bounded, inert request-projection candidate. Cannot activate it.
    PrepareContext,
    /// Request a host-reviewed, bounded remote count and summary. Never approves expenditure.
    RequestBudgetedSummary,
}

/// Exclusive recipe for an already-admitted synchronous compaction; never a trigger.
pub const SUMMARY_STRATEGY: &str = "context.summary";

/// Strategy key for selecting a replacement implementation of a named model tool.
#[must_use]
pub fn tool_strategy(name: &str) -> String {
    format!("tool.{name}")
}

/// How contributions at the same named extension point compose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContributionKind {
    /// An observer cannot change an outcome.
    Observation,
    /// Ordered composition of transformations.
    Transformation,
    /// Combine independent values.
    Additive,
    /// The operator selects a single implementation.
    Strategy,
    /// All gates must admit the operation.
    MandatoryGate,
}

/// Plain user-role guidance. There is deliberately no role, template or selector here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PromptFragment {
    /// Literal text, validated by composition before publication.
    pub text: String,
}

/// Immutable interaction milestone in the current effective lineage. At most one anchor per kind.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PromptAnchor {
    /// First eligible plain user input.
    InitialTask,
    /// Next eligible plain user input after the first.
    FirstFollowUp,
    /// First eligible follow-up following an ordinary tool result since the preceding user input.
    FirstToolFollowUp,
}

/// An already resolved rule; this is pure data and never receives session objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchoredPrompt {
    /// Milestone at which the fragment first contributes.
    pub anchor: PromptAnchor,
    /// Literal, bounded model-facing content.
    pub fragment: PromptFragment,
}

/// A declared public-programming interface, never a substitute for native binary compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    /// Interface version understood by the host.
    pub api_version: u32,
    /// Stable plugin identity. The runtime also checks the resident owner.
    pub plugin: PluginId,
    /// Revision of this plugin's own contribution contract. Dependencies pin the exact revision.
    pub revision: u32,
    /// Optional contribution; independently subject to the session profile grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<PromptFragment>,
    /// Conditional user-role fragments, independently authorized from static prompt contributions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub turn_prompts: BTreeMap<PromptAnchor, PromptFragment>,
    /// Bounded user-role recipe for the host-owned summary request, never session instructions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_request: Option<PromptFragment>,
    /// Operations this declaration may request, subject to current profile authority.
    #[serde(default)]
    pub capabilities: BTreeSet<PluginCapability>,
    /// Required owner and exact revision.
    #[serde(default)]
    pub requires: BTreeMap<PluginId, u32>,
    /// If installed, this dependency must be compatible and come first.
    #[serde(default)]
    pub optional: BTreeMap<PluginId, u32>,
    /// Incompatible co-resident plugin identities.
    #[serde(default)]
    pub conflicts: BTreeSet<PluginId>,
    /// Contributions by shared extension-point key.
    #[serde(default)]
    pub contributions: BTreeMap<String, ContributionKind>,
}
impl PluginManifest {
    /// A declaration with no dependencies, contributions, or host authority.
    #[must_use]
    pub fn new(plugin: PluginId) -> Self {
        Self {
            api_version: PLUGIN_MANIFEST_VERSION,
            plugin,
            revision: 1,
            prompt: None,
            turn_prompts: BTreeMap::new(),
            summary_request: None,
            capabilities: BTreeSet::new(),
            requires: BTreeMap::new(),
            optional: BTreeMap::new(),
            conflicts: BTreeSet::new(),
            contributions: BTreeMap::new(),
        }
    }
}

/// Operator-selected order and exclusive strategies. This is not an execution grant.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CompositionPolicy {
    /// Explicit alternate models by profile and provider. No entry means no alternate,
    /// regardless of the models present in the catalogue or declared by a plugin.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fallback_models: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// Lower numbers run first among all currently ready plugins. Default is zero.
    pub priorities: BTreeMap<PluginId, i32>,
    /// Exact implementation selected for each ambiguous strategy point.
    pub strategies: BTreeMap<String, PluginId>,
    /// Operator selection of packaged plugins. Absent uses executable defaults; empty selects none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundled: Option<BTreeSet<PluginId>>,
}

#[cfg(test)]
#[path = "../tests/unit/plugin_manifest.rs"]
mod tests;
