//! Read-only execution path. It deliberately cannot install or activate a projection.
use super::{CannotPrepare, ObservationPolicy, prepare};
use norte_code_plugin_api::{
    ExtensionError, HistoryWindowOutcome, PluginCapability, PluginId, PluginManifest,
    SessionAction, SessionOperations,
};
use std::num::NonZeroUsize;

const ITEMS: u64 = 32;
const PAGES: usize = 4;

/// Only the grant necessary to preview visible history. No store, SDK layer, job
/// authority, or control of another session is requested by this command.
#[must_use]
pub fn manifest() -> PluginManifest {
    let mut manifest = PluginManifest::new(PluginId::new(super::EXTENSION_ID));
    manifest.capabilities.extend([
        PluginCapability::ReadHistory,
        PluginCapability::ReadContext,
        PluginCapability::ActivateContext,
        PluginCapability::PrepareContext,
        PluginCapability::RequestBudgetedSummary,
    ]);
    manifest
        .capabilities
        .insert(PluginCapability::TransformContext);
    manifest.contributions.insert(
        norte_code_plugin_api::context_projection::AUTOMATIC_CONTEXT.into(),
        norte_code_plugin_api::ContributionKind::Strategy,
    );
    manifest
        .capabilities
        .insert(PluginCapability::GuideCompactionSummary);
    manifest.contributions.insert(
        norte_code_plugin_api::SUMMARY_STRATEGY.into(),
        norte_code_plugin_api::ContributionKind::Strategy,
    );
    manifest.summary_request = Some(norte_code_plugin_api::PromptFragment {
        text: "Prepare a verification-first handoff. Lead with the current goal and the latest user instructions. Record decisions, exact evidence, failed checks, and unresolved questions. Preserve concrete file paths, commands, child session and job IDs, and pending question_id values. Separate verified facts from assumptions. Do not invent progress, expose private reasoning, or call tools. Return only the handoff.".into(),
    });
    manifest
        .capabilities
        .insert(PluginCapability::SelectCompactionRetention);
    manifest.contributions.insert(
        norte_code_plugin_api::retention::STRATEGY.into(),
        norte_code_plugin_api::ContributionKind::Strategy,
    );
    manifest
}

/// Invocation-bound preview for the first public operation gate.
pub struct Preview {
    policy: ObservationPolicy,
    visible_byte_budget: usize,
    recent_turns: NonZeroUsize,
}

impl Preview {
    /// Configuration is supplied by the operator rather than inferred from model names.
    #[must_use]
    pub fn new(
        policy: ObservationPolicy,
        visible_byte_budget: usize,
        recent_turns: NonZeroUsize,
    ) -> Self {
        Self {
            policy,
            visible_byte_budget,
            recent_turns,
        }
    }
}

#[async_trait::async_trait]
impl SessionAction for Preview {
    async fn run(
        &self,
        arguments: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        if !arguments.is_empty() {
            return Err(ExtensionError::Invalid);
        }
        // Both number of pages and total number of items are bounded. Never widen
        // the grant, invoke legacy unbounded export, or apply a partial reduction.
        let mut pages = Vec::new();
        let mut cursor = None;
        for _ in 0..PAGES {
            match ops.history(cursor, ITEMS).await?.outcome {
                HistoryWindowOutcome::Page { items, next } => {
                    if items.len() > usize::try_from(ITEMS).map_err(|_| ExtensionError::TooLarge)? {
                        return Err(ExtensionError::TooLarge);
                    }
                    pages.push(items);
                    if next.is_none() {
                        let chronological = pages.into_iter().rev().flatten().collect::<Vec<_>>();
                        return match prepare(
                            &chronological,
                            self.policy,
                            self.visible_byte_budget,
                            self.recent_turns,
                        ) {
                            Ok(p) => Ok(format!(
                                "Preview only: {} eligible result part(s), {} → {} visible text bytes. No projection activated.",
                                p.edits.len(),
                                p.before,
                                p.after
                            )),
                            Err(CannotPrepare::ProtectedBytes { minimum }) => Ok(format!(
                                "No proposal: protected visible text needs at least {minimum} bytes."
                            )),
                            Err(CannotPrepare::AmbiguousIdentity) => Err(ExtensionError::Invalid),
                            Err(CannotPrepare::SizeOverflow) => Err(ExtensionError::TooLarge),
                        };
                    }
                    cursor = next;
                }
                HistoryWindowOutcome::EarlierHistoryUnavailable => {
                    return Ok("No proposal: earlier history has no verifiable boundary.".into());
                }
                HistoryWindowOutcome::StaleCursor => {
                    return Ok("No proposal: the history snapshot changed.".into());
                }
                HistoryWindowOutcome::ArchivedHistoryUnsupported => {
                    return Ok("No proposal: archived history is unavailable.".into());
                }
                HistoryWindowOutcome::ItemTooLarge => return Err(ExtensionError::TooLarge),
            }
        }
        Err(ExtensionError::TooLarge)
    }
}

/// Independently contributed public actions. Creating a policy does not activate it.
pub struct ContextCompaction;

impl norte_code_plugin_api::SessionExtension for ContextCompaction {
    fn manifest(&self) -> PluginManifest {
        manifest()
    }

    fn retention_policy(
        &self,
    ) -> Option<std::sync::Arc<dyn norte_code_plugin_api::retention::RetentionPolicy>> {
        Some(std::sync::Arc::new(FirstInput))
    }
    fn context_strategy(
        &self,
    ) -> Option<std::sync::Arc<dyn norte_code_plugin_api::context_projection::ContextStrategy>>
    {
        Some(std::sync::Arc::new(super::activate::Activate))
    }

    fn actions(&self) -> Vec<norte_code_plugin_api::ActionContribution> {
        use norte_code_plugin_api::{ActionContribution, CommandName, CommandSpec};
        let Ok(name) = CommandName::new("context-preview") else {
            return Vec::new();
        };
        let Ok(activate) = CommandName::new("context-activate") else {
            return Vec::new();
        };
        let mut actions = vec![ActionContribution {
            command: CommandSpec {
                name,
                description: "Preview reductions of historical tool output; no request or transcript is changed.".into(),
                arguments: Vec::new(),
            },
            action: std::sync::Arc::new(Preview::new(ObservationPolicy::Mask,256,NonZeroUsize::MIN)),
        }, ActionContribution {
            command:CommandSpec{name:activate, description:"Apply a bounded request-only projection; the transcript remains unchanged.".into(), arguments:vec![norte_code_plugin_api::CommandArgument { name:"visible-bytes".into(), description:"Maximum visible bytes; not an estimated model token limit.".into(), required:false, choices:Vec::new() }]},
            action:std::sync::Arc::new(super::activate::Activate),
        }];
        actions.extend(super::speculative::actions());
        actions
    }
}

struct FirstInput;
impl norte_code_plugin_api::retention::RetentionPolicy for FirstInput {
    fn nominate(&self, offered: &[norte_code_plugin_api::retention::Candidate]) -> Option<u8> {
        offered.first().map(|row| row.ticket)
    }
}
