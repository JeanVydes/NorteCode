//! One policy authority for declarations, host inspection and actual dispatch.
//! Configured policy comes directly from the current published configuration;
//! session decisions and pending human responses have independent lifetimes.
mod control;
mod evaluation;
mod identity;
mod invocation;
mod pending;
mod turn;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::configuration::ConfigAuthority;
use norte::SessionId;

pub use evaluation::{ApprovalDecision, ApprovalEvaluation, ApprovalSource};
use evaluation::{ApprovalDecision as Rule, Subject};
pub(super) use identity::{ToolIdentities, ToolIdentity};
pub(super) use invocation::SessionPolicy;
pub use norte_code_wire::RuleScope;
pub use pending::PendingApproval;
pub use turn::TurnRestriction;

/// The host's effective view, not an authorization token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolStatus {
    /// Name shown to the model.
    pub name: String,
    /// Whether policy permits the invocation without asking.
    pub allowed: bool,
    /// Source of the effective rule.
    pub scope: RuleScope,
    /// Exact observed decision, source and revision (legacy scope is a projection).
    pub evaluation: ApprovalEvaluation,
}

impl ToolIdentity {
    fn matches(&self, selector: &str, name: &str, allow: bool) -> bool {
        selector == self.key || (selector == name && (!allow || self.builtin))
    }

    fn restricts(&self, policy: &norte_code_config::ApprovalsConfig, name: &str) -> Option<Rule> {
        if policy.deny.iter().any(|s| self.matches(s, name, false)) {
            Some(Rule::Deny)
        } else if policy.ask.iter().any(|s| self.matches(s, name, false)) {
            Some(Rule::Ask)
        } else {
            None
        }
    }
}

pub(super) struct ApprovalRules {
    config: Arc<ConfigAuthority>,
    dynamic: Mutex<DynamicRules>,
    pending: pending::Pending,
}

#[derive(Default)]
struct DynamicRules {
    sessions: BTreeMap<SessionId, BTreeMap<String, Rule>>,
    revision: u64,
    turns: turn::TurnRules,
}

impl ApprovalRules {
    pub(super) fn from_authority(config: Arc<ConfigAuthority>) -> Self {
        Self {
            config,
            dynamic: Mutex::default(),
            pending: pending::Pending::default(),
        }
    }

    fn dynamic(&self) -> MutexGuard<'_, DynamicRules> {
        self.dynamic.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn evaluate(&self, subject: &Subject<'_>) -> ApprovalEvaluation {
        let dynamic = self.dynamic();
        subject.evaluate(&self.config.active(), &dynamic)
    }

    pub(super) fn status(
        &self,
        session: SessionId,
        turn: Option<u64>,
        name: &str,
        identity: &ToolIdentity,
        profile: Option<&str>,
        overlay: Option<&norte_code_config::ApprovalsConfig>,
    ) -> ToolStatus {
        let evaluation = self.evaluate(&Subject {
            session,
            turn,
            name,
            identity,
            profile,
            overlay,
            arguments: None,
        });
        ToolStatus {
            name: name.to_owned(),
            allowed: evaluation.decision == Rule::Allow,
            scope: evaluation.source.legacy(),
            evaluation,
        }
    }

    #[cfg(test)]
    pub(super) fn denies(&self, session: SessionId, name: &str) -> bool {
        !self
            .status(
                session,
                None,
                name,
                &ToolIdentity::builtin(name),
                None,
                None,
            )
            .allowed
    }

    fn edit(&self, session: SessionId, change: impl FnOnce(&mut BTreeMap<String, Rule>)) {
        let mut dynamic = self.dynamic();
        let rules = dynamic.sessions.entry(session).or_default();
        change(rules);
        if rules.is_empty() {
            dynamic.sessions.remove(&session);
        }
        dynamic.revision = dynamic.revision.saturating_add(1);
    }

    pub(super) fn forget_session(&self, session: SessionId, tool: &str) {
        self.edit(session, |rules| {
            rules.remove(tool);
        });
    }

    pub(super) fn allow_session(&self, session: SessionId, tool: &str) {
        self.edit(session, |rules| {
            rules.insert(tool.to_owned(), Rule::Allow);
        });
    }

    pub(super) fn deny_session(&self, session: SessionId, tool: &str) {
        self.edit(session, |rules| {
            rules.insert(tool.to_owned(), Rule::Deny);
        });
    }

    pub(super) fn load_session(&self, session: SessionId, denied: &[String], allowed: &[String]) {
        self.edit(session, |rules| {
            rules.clear();
            rules.extend(allowed.iter().cloned().map(|s| (s, Rule::Allow)));
            rules.extend(denied.iter().cloned().map(|s| (s, Rule::Deny)));
        });
    }
}
