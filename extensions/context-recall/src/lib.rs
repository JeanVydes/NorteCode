//! Retrieve bounded evidence for an explicit query from scoped canonical observations.
//! The same public projection port serves an external plugin or a bundled one.
#![forbid(unsafe_code)]

use norte_code_plugin_api::{
    ActionContribution, CommandArgument, CommandName, CommandSpec, ExtensionError,
    HistoryContentPayload, PluginCapability, PluginId, PluginManifest, SessionAction,
    SessionExtension, SessionOperations,
    context_projection::{ContextEdit, ProjectionEdits, ProjectionProposal, ScopedContextSnapshot},
};
use std::sync::Arc;

/// Selectable context-retrieval contribution. No code or capability is inherited from compaction.
pub struct ContextRecall;
const OWNER: &str = "context-recall";
const HIDDEN: &str = "[older observation not selected for this query]";
const MAX_TERM_BYTES: usize = 128;
const EXCERPT_RADIUS: usize = 192;

/// Produce bounded observations around an exact, case-sensitive Unicode search witness.
fn excerpt(text: &str, query: &str) -> Option<String> {
    let found = text.find(query)?;
    let left = text.ceil_char_boundary(found.saturating_sub(EXCERPT_RADIUS));
    let right = text.floor_char_boundary(
        found
            .saturating_add(query.len())
            .saturating_add(EXCERPT_RADIUS)
            .min(text.len()),
    );
    let mut out = String::new();
    if left > 0 {
        out.push_str("… ");
    }
    out.push_str(&text[left..right]);
    if right < text.len() {
        out.push_str(" …");
    }
    Some(out)
}

/// Plan from a snapshot without activating it. No match leaves the current selection unchanged.
///
/// # Errors
/// Rejects empty/oversized query, missing turn boundaries and an oversized/ambiguous candidate.
pub fn select(
    snapshot: &ScopedContextSnapshot,
    query: &str,
) -> Result<Option<ProjectionEdits>, ExtensionError> {
    if query.trim().is_empty() || query.len() > MAX_TERM_BYTES {
        return Err(ExtensionError::Invalid);
    }
    let Some(latest) = snapshot
        .items
        .iter()
        .rev()
        .find_map(|i| i.turn_id.as_deref())
    else {
        return Ok(None);
    };
    let mut matched = false;
    let mut edits = Vec::new();
    for item in &snapshot.items {
        let Some(turn) = item.turn_id.as_deref() else {
            continue;
        };
        if turn == latest {
            continue;
        }
        let Some(target) = item.id.as_ref().and_then(|id| snapshot.editable.get(id)) else {
            continue;
        };
        let text = match &item.content {
            HistoryContentPayload::Text(s) => s,
            HistoryContentPayload::Structured(s) => &s.content,
        };
        let replacement = match excerpt(text, query) {
            Some(found) => {
                matched = true;
                found
            }
            None if text.len() > HIDDEN.len() => HIDDEN.into(),
            None => continue,
        };
        edits.push(ContextEdit {
            target: *target,
            replacement,
        });
    }
    if !matched {
        return Ok(None);
    }
    edits
        .try_into()
        .map(Some)
        .map_err(|_| ExtensionError::TooLarge)
}

#[async_trait::async_trait]
impl SessionAction for ContextRecall {
    async fn run(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        let [query] = args else {
            return Err(ExtensionError::Invalid);
        };
        let port = ops.context_projection()?;
        let snapshot = port.snapshot().await?;
        let Some(edits) = select(&snapshot, query)? else {
            return Ok(
                "No matching eligible historical observation; active context unchanged.".into(),
            );
        };
        let revision = port
            .activate(ProjectionProposal {
                source: snapshot.source,
                expected_active: snapshot.active_revision,
                edits,
            })
            .await?;
        Ok(format!("Activated retrieved context revision {revision}."))
    }
}
impl SessionExtension for ContextRecall {
    fn manifest(&self) -> PluginManifest {
        let mut m = PluginManifest::new(PluginId::new(OWNER));
        m.capabilities.extend([
            PluginCapability::ReadContext,
            PluginCapability::ReadHistory,
            PluginCapability::ActivateContext,
        ]);
        m
    }
    fn actions(&self) -> Vec<ActionContribution> {
        let Ok(name) = CommandName::new(OWNER) else {
            return Vec::new();
        };
        vec![ActionContribution{command:CommandSpec{name,description:"Restore bounded matching excerpts from earlier tool results on future requests.".into(),
            arguments:vec![CommandArgument{name:"term".into(),description:"Exact text to retrieve, up to 128 UTF-8 bytes.".into(),required:true,choices:Vec::new()}]},
            action:Arc::new(Self)}]
    }
}
