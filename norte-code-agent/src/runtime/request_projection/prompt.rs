//! Request-only user-role contributions; no historical writes and no extension callbacks.
use super::LiveProjection;
use norte::{Message, Part, Role};
use norte_code_plugin_api::{AnchoredPrompt, PluginId, PromptAnchor};
use std::sync::Arc;

/// Host-only binding of resolved static fragments to their live profile/registry permits.
#[derive(Clone)]
pub struct PromptGuidance {
    fragments: Arc<[(PluginId, AnchoredPrompt)]>,
    grant: LiveProjection,
}
impl PromptGuidance {
    /// Binds a validated ordered set to a fresh admission check for each provider call.
    #[must_use]
    pub fn new<G: Send + Sync + 'static>(
        fragments: Vec<(PluginId, AnchoredPrompt)>,
        check: impl Fn() -> Option<G> + Send + Sync + 'static,
    ) -> Self {
        Self {
            fragments: fragments.into(),
            grant: LiveProjection::new(Arc::new(check)),
        }
    }
    pub(super) fn apply(&self, history: &mut [Message]) -> Option<LiveProjection> {
        let anchors = anchors(history);
        let mut additions = std::collections::BTreeMap::<usize, Vec<Part>>::new();
        for (owner, rule) in self.fragments.iter() {
            if let Some(index) = anchors.get(&rule.anchor) {
                additions
                    .entry(*index)
                    .or_default()
                    .push(Part::text(format!(
                        "[Optional extension guidance from {}]\n{}\n[End extension guidance]\n",
                        owner.as_str(),
                        rule.fragment.text
                    )));
            }
        }
        if additions.is_empty() {
            return None;
        }
        for (index, parts) in additions {
            history.get_mut(index)?.parts.splice(0..0, parts);
        }
        Some(self.grant.clone())
    }
}
/// No payload inspection except the established plain-text eligibility check. Record each
/// milestone at most once so repeated tool cycles and long transcripts cannot amplify a rule.
fn anchors(history: &[Message]) -> std::collections::BTreeMap<PromptAnchor, usize> {
    let mut found = std::collections::BTreeMap::new();
    let mut tool_since_input = false;
    for (i, m) in history.iter().enumerate() {
        if m.role == Role::Tool
            && m.origin.is_none()
            && matches!(m.parts.as_slice(), [part] if super::editable(part).is_some())
        {
            tool_since_input = true;
        } else if m.role == Role::User {
            if m.origin.is_some() || m.parts.is_empty() || !m.parts.iter().all(
                |p| matches!(p, Part::Text(t) if t.continuity.is_none() && t.citations.is_empty())
            ) || !m.parts.iter().any(|p| matches!(p, Part::Text(t) if !t.text.trim().is_empty())) {
                continue;
            }
            // Only an eligible task can consume the preceding tool milestone.
            let tool_work = std::mem::take(&mut tool_since_input);
            if let std::collections::btree_map::Entry::Vacant(first) =
                found.entry(PromptAnchor::InitialTask)
            {
                first.insert(i);
            } else {
                found.entry(PromptAnchor::FirstFollowUp).or_insert(i);
                if tool_work {
                    found.entry(PromptAnchor::FirstToolFollowUp).or_insert(i);
                    break;
                }
            }
        }
    }
    found
}
impl super::super::Harness {
    pub(in crate::runtime) fn project_guidance(
        &self,
        history: &mut [Message],
        other: Option<LiveProjection>,
    ) -> Option<LiveProjection> {
        let guidance = self
            .activation
            .as_ref()
            .and_then(|a| a.guidance.as_ref())
            .and_then(|g| g.apply(history));
        match (other, guidance) {
            (Some(a), Some(b)) => Some(LiveProjection::new(Arc::new(move || {
                Some((a.admit().ok()?, b.admit().ok()?))
            }))),
            (a, b) => a.or(b),
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/runtime/prompt_anchors.rs"]
mod tests;
