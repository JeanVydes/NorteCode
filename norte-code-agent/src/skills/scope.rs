//! Profile-scoped skill visibility and session activation.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{MutexGuard, PoisonError};

use norte::SessionId;

use super::{Skill, SkillRegistry};

impl SkillRegistry {
    /// A profile-local catalogue sharing immutable skill bodies and session activation state.
    /// Omit discovery warnings: their paths can name entries excluded from this view.
    pub(crate) fn select(&self, keep: impl Fn(&Skill) -> bool) -> Self {
        Self {
            skills: self
                .skills
                .iter()
                .filter(|(_, skill)| keep(skill))
                .map(|(id, skill)| (id.clone(), skill.clone()))
                .collect(),
            active: self.active.clone(),
            warnings: Vec::new(),
            limits: self.limits,
        }
    }

    /// Marks a skill active for a session, returning the skill.
    ///
    /// # Errors
    ///
    /// Returns a message when no skill has that name.
    pub fn activate(
        &self,
        session: Option<SessionId>,
        name: &str,
    ) -> std::result::Result<&Skill, String> {
        let skill = self
            .get(name)
            .ok_or_else(|| format!("unknown skill `{name}`; {}", self.names_hint()))?;
        if let Some(session) = session {
            self.lock_active()
                .entry(session)
                .or_default()
                .insert(name.to_owned());
        }
        Ok(skill)
    }

    /// Marks a skill inactive for a session. Unknown names are harmless.
    pub fn deactivate(&self, session: Option<SessionId>, name: &str) {
        if let Some(session) = session
            && let Some(active) = self.lock_active().get_mut(&session)
        {
            active.remove(name);
        }
    }

    /// Whether a skill is active for a session.
    #[must_use]
    pub fn is_active(&self, session: Option<SessionId>, name: &str) -> bool {
        self.skills.contains_key(name)
            && session.is_some_and(|session| {
                self.lock_active()
                    .get(&session)
                    .is_some_and(|active| active.contains(name))
            })
    }

    /// The names active for a session.
    #[must_use]
    pub fn active(&self, session: Option<SessionId>) -> Vec<String> {
        session.map_or_else(Vec::new, |session| {
            self.lock_active()
                .get(&session)
                .map(|active| {
                    active
                        .iter()
                        .filter(|name| self.skills.contains_key(*name))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        })
    }

    pub(super) fn names_hint(&self) -> String {
        if self.skills.is_empty() {
            return "no skills are installed".to_owned();
        }
        let names: Vec<&str> = self.skills.keys().map(String::as_str).collect();
        format!("known skills: {}", names.join(", "))
    }

    fn lock_active(&self) -> MutexGuard<'_, BTreeMap<SessionId, BTreeSet<String>>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
