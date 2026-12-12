//! Request-only user-role contributions; no historical writes and no extension callbacks.
use super::LiveProjection;
use norte::{Message, Part, Role};
use norte_code_plugin_api::{PluginId, PromptFragment};
use std::sync::Arc;

/// Host-only binding of resolved static fragments to their live profile/registry permits.
#[derive(Clone)]
pub struct PromptGuidance {
    fragments: Arc<[(PluginId, PromptFragment)]>,
    grant: LiveProjection,
}
impl PromptGuidance {
    /// Binds a validated ordered set to a fresh admission check for each provider call.
    #[must_use]
    pub fn new<G: Send + Sync + 'static>(
        fragments: Vec<(PluginId, PromptFragment)>,
        check: impl Fn() -> Option<G> + Send + Sync + 'static,
    ) -> Self {
        Self {
            fragments: fragments.into(),
            grant: LiveProjection::new(Arc::new(check)),
        }
    }
    pub(super) fn apply(&self, history: &mut [Message]) -> Option<LiveProjection> {
        let user = history.iter_mut().find(|m| m.role == Role::User && m.origin.is_none()
            && !m.parts.is_empty() && m.parts.iter().all(|p| matches!(p, Part::Text(t) if t.continuity.is_none() && t.citations.is_empty())))?;
        let guidance = self.fragments.iter().map(|(owner, f)| {
            Part::text(format!(
                "[Optional extension guidance from {}]
{}
[End extension guidance]
",
                owner.as_str(),
                f.text
            ))
        });
        user.parts.splice(0..0, guidance);
        Some(self.grant.clone())
    }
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
