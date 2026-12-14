//! Effective policy is ordered by severity, then by named authority. No map
//! iteration order or display-name collision can make a deny an allow.
use super::super::configuration::RuntimeConfiguration;
use super::{DynamicRules, RuleScope, ToolIdentity};
use norte::id::{Digest, SessionId};
use norte_code_config::{ApprovalsConfig, ToolCeiling};

/// Whether a call may proceed, requires a fresh decision, or is forbidden.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ApprovalDecision {
    /// Eligible without a further human response.
    Allow,
    /// Needs a fresh scoped invocation decision.
    Ask,
    /// Must not execute.
    Deny,
}

/// Provenance of a host policy evaluation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalSource {
    /// No explicit policy was configured.
    Default,
    /// Mandatory service policy.
    Host,
    /// Additional restrictions from the service's bound workspace.
    Workspace,
    /// The selected registered agent.
    Agent,
    /// Durable user rule or narrower custom-agent binding.
    Session,
    /// Restriction bound to one active admission and optionally exact arguments.
    Turn,
}

/// Non-sensitive receipt of a policy evaluation (no tool arguments or credentials).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApprovalEvaluation {
    /// What the host decided.
    pub decision: ApprovalDecision,
    /// Which authority supplied the effective rule.
    pub source: ApprovalSource,
    /// Static configuration generation.
    pub config_revision: u64,
    /// Dynamic restrictions revision.
    pub decision_revision: u64,
}

impl ApprovalSource {
    pub(super) fn legacy(self) -> RuleScope {
        match self {
            Self::Default => RuleScope::Default,
            Self::Session | Self::Turn => RuleScope::Session,
            Self::Host | Self::Workspace | Self::Agent => RuleScope::Global,
        }
    }
}

pub(super) struct Subject<'a> {
    pub(super) session: SessionId,
    pub(super) turn: Option<u64>,
    pub(super) name: &'a str,
    pub(super) identity: &'a ToolIdentity,
    pub(super) profile: Option<&'a str>,
    pub(super) overlay: Option<&'a ApprovalsConfig>,
    pub(super) arguments: Option<Digest>,
}

impl Subject<'_> {
    fn matches(&self, keys: &[String], grant: bool) -> bool {
        keys.iter()
            .any(|s| self.identity.matches(s, self.name, grant))
    }

    fn ceiling(&self, rule: &ToolCeiling) -> Option<ApprovalDecision> {
        if rule.only.as_ref().is_some_and(|k| !self.matches(k, true))
            || self.matches(&rule.deny, false)
        {
            Some(ApprovalDecision::Deny)
        } else if self.matches(&rule.ask, false) {
            Some(ApprovalDecision::Ask)
        } else {
            None
        }
    }

    pub(super) fn evaluate(
        &self,
        snapshot: &RuntimeConfiguration,
        dynamic: &DynamicRules,
    ) -> ApprovalEvaluation {
        use ApprovalDecision::{Allow, Ask, Deny};
        use ApprovalSource::{Agent, Host, Session, Turn, Workspace};
        let profile = self.profile.map_or_else(
            || Some(snapshot.default_profile()),
            |id| snapshot.profile(id),
        );
        let mut best = (Allow, ApprovalSource::Default);
        let mut apply = |rule: Option<ApprovalDecision>, source| {
            if let Some(rule) = rule
                && (rule > best.0 || (rule == Allow && best.1 == ApprovalSource::Default))
            {
                best = (rule, source);
            }
        };
        let policy = snapshot.tool_policy();
        apply(self.ceiling(&policy.host), Host);
        apply(self.ceiling(&policy.workspace), Workspace);
        let agent = profile.map_or(Some(Deny), |p| {
            if !super::super::tool_selection::configured(&p.tools).allows(self.name)
                || self.matches(&p.approvals.deny, false)
            {
                Some(Deny)
            } else if self.matches(&p.approvals.ask, false) {
                Some(Ask)
            } else {
                None
            }
        });
        apply(agent, Agent);
        apply(
            self.overlay
                .and_then(|a| self.identity.restricts(a, self.name)),
            Session,
        );
        let rules = dynamic.sessions.get(&self.session);
        let local = rules.and_then(|m| {
            m.iter()
                .filter(|(key, action)| self.identity.matches(key, self.name, **action == Allow))
                .map(|(_, rule)| *rule)
                .max()
        });
        apply(local, Session);
        apply(dynamic.turns.evaluate(self), Turn);
        if let Some(p) = profile
            && self.matches(&p.approvals.allow, true)
        {
            apply(Some(Allow), Agent);
        }
        ApprovalEvaluation {
            decision: best.0,
            source: best.1,
            config_revision: snapshot.revision(),
            decision_revision: dynamic.revision,
        }
    }
}
