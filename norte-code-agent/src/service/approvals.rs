//! The rules that decide whether a tool call may run.
//!
//! A rule is a static gate, applied where the call runs: a tool named in `deny`
//! is refused before it does anything, and the refusal reaches the model as a
//! tool result it reads exactly like a failure, so it can adapt. There is no
//! prompt and no parked turn: the engine has no phase to wait for a person in -
//! and therefore no grant to issue either: what a person allows is written down
//! as a rule, and a rule outlives the turn that asked for it.
//!
//! The gate is an interceptor the engine consults immediately before a call
//! runs, which is the one place every tool passes through, so a rule and the
//! list a client draws cannot disagree: both read the same [`ApprovalRules`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::runtime::{ConsultationPoint, Interception, InterceptionContext, TurnInterceptor};
use norte::{Result, SessionId};
use norte_code_config::ApprovalsConfig;

use super::tooling::ToolActivity;

/// Where a rule comes from.
///
/// It is the wire's own scope: the tool list travels with it, so the host and
/// the client cannot disagree about the set. `Default` is the one every
/// session starts with, which is the whole reason the list is worth asking for.
pub use norte_code_wire::RuleScope;

/// How a tool is decided, and by which rule.
///
/// The client asks for this rather than reading the rules itself: `deny` wins
/// over `allow`, and which of the two applies is the whole question a person
/// opening the tool list is asking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolStatus {
    /// The name the model calls it by.
    pub name: String,
    /// Whether a call to it runs.
    pub allowed: bool,
    /// Where the rule comes from.
    pub scope: RuleScope,
}

/// What a rule says about one tool.
///
/// One decision, not membership in two sets: a tool is allowed or denied, never
/// both, so a change from one to the other is a single write and no reader can
/// see the tool in neither list or in both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    Allow,
    Deny,
}

impl Rule {
    fn allows(self) -> bool {
        self == Self::Allow
    }
}

/// Global and per-session rules.
///
/// Global rules live in the config file; session rules are mirrored into the
/// logical session, so a restart keeps them. The whole table sits under one
/// lock: the two scopes are read together to decide a call, and a transition
/// that touched two locks could be observed half applied.
#[derive(Debug, Default)]
pub(super) struct ApprovalRules {
    rules: Mutex<RuleTable>,
}

#[derive(Debug, Default)]
struct RuleTable {
    global: BTreeMap<String, Rule>,
    profiles: BTreeMap<String, BTreeMap<String, Rule>>,
    session: BTreeMap<SessionId, BTreeMap<String, Rule>>,
}

impl RuleTable {
    /// Applies one rule list, deny last so a tool named in both is denied.
    fn configured(config: &ApprovalsConfig) -> BTreeMap<String, Rule> {
        config
            .allow
            .iter()
            .map(|name| (name.clone(), Rule::Allow))
            .chain(config.deny.iter().map(|name| (name.clone(), Rule::Deny)))
            .collect()
    }

    fn decide(
        &self,
        session: SessionId,
        tool: &str,
        profile: Option<&str>,
    ) -> Option<(Rule, RuleScope)> {
        let global = match profile {
            None => &self.global,
            Some(id) => match self.profiles.get(id) {
                Some(rules) => rules,
                None => return Some((Rule::Deny, RuleScope::Global)),
            },
        };
        if let Some(rule) = self.session.get(&session).and_then(|rules| rules.get(tool)) {
            return Some((*rule, RuleScope::Session));
        }
        global.get(tool).map(|rule| (*rule, RuleScope::Global))
    }
}

impl ApprovalRules {
    pub(super) fn new(config: &ApprovalsConfig) -> Self {
        let table = RuleTable {
            global: RuleTable::configured(config),
            ..Default::default()
        };
        Self {
            rules: Mutex::new(table),
        }
    }

    pub(super) fn replace_profiles(
        &self,
        default: &norte_code_config::Config,
        profiles: &BTreeMap<String, norte_code_config::Config>,
    ) {
        let mut table = self.table();
        table.global = RuleTable::configured(&default.approvals);
        table.profiles = profiles
            .iter()
            .filter(|(id, _)| *id != &default.id)
            .map(|(id, config)| (id.clone(), RuleTable::configured(&config.approvals)))
            .collect();
    }

    fn table(&self) -> std::sync::MutexGuard<'_, RuleTable> {
        self.rules.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a rule refuses this tool.
    ///
    /// A session rule overrides a global one for that session; with no rule at
    /// all the tool runs.
    #[cfg(test)]
    pub(super) fn denies(&self, session: SessionId, tool: &str) -> bool {
        self.table()
            .decide(session, tool, None)
            .is_some_and(|(rule, _)| rule == Rule::Deny)
    }

    fn set_session(&self, session: SessionId, tool: &str, rule: Rule) {
        self.table()
            .session
            .entry(session)
            .or_default()
            .insert(tool.to_owned(), rule);
    }

    /// The session's rule for a tool, forgotten.
    pub(super) fn forget_session(&self, session: SessionId, tool: &str) {
        let mut table = self.table();
        if let Some(rules) = table.session.get_mut(&session) {
            rules.remove(tool);
            if rules.is_empty() {
                table.session.remove(&session);
            }
        }
    }

    pub(super) fn allow_session(&self, session: SessionId, tool: &str) {
        self.set_session(session, tool, Rule::Allow);
    }

    pub(super) fn deny_session(&self, session: SessionId, tool: &str) {
        self.set_session(session, tool, Rule::Deny);
    }

    /// Replaces a session's rules with what was persisted for it.
    ///
    /// A persisted deny wins over a persisted allow for the same tool: the
    /// lists are written by a transition that keeps them disjoint, and a file
    /// that names a tool in both is read the way a call is decided.
    pub(super) fn load_session(&self, session: SessionId, denied: &[String], allowed: &[String]) {
        let mut table = self.table();
        let rules = table.session.entry(session).or_default();
        rules.clear();
        for tool in allowed {
            rules.insert(tool.clone(), Rule::Allow);
        }
        for tool in denied {
            rules.insert(tool.clone(), Rule::Deny);
        }
    }

    /// Where a tool's rule comes from, and what it says.
    pub(super) fn status(
        &self,
        session: SessionId,
        tool: &str,
        profile: Option<&str>,
    ) -> (bool, RuleScope) {
        match self.table().decide(session, tool, profile) {
            Some((rule, scope)) => (rule.allows(), scope),
            None => (true, RuleScope::Default),
        }
    }
}

/// An interceptor that consults approval rules before any tool call runs.
#[derive(Debug)]
pub(super) struct ToolRuleInterceptor {
    rules: Arc<ApprovalRules>,
    activity: Arc<ToolActivity>,
    profile: Option<String>,
}

impl ToolRuleInterceptor {
    pub(super) fn new(
        rules: Arc<ApprovalRules>,
        activity: Arc<ToolActivity>,
        profile: Option<String>,
    ) -> Self {
        Self {
            rules,
            activity,
            profile,
        }
    }
}

#[async_trait::async_trait]
impl TurnInterceptor for ToolRuleInterceptor {
    fn name(&self) -> &'static str {
        "rules"
    }

    async fn intercept(&self, context: &InterceptionContext<'_>) -> Result<Interception> {
        let ConsultationPoint::ToolCall { call } = &context.point else {
            return Ok(Interception::Continue);
        };
        if !self
            .rules
            .status(context.session, call.name.as_str(), self.profile.as_deref())
            .0
        {
            let reason = format!(
                "`{}` is denied by the approval rules; change the rule before calling it",
                call.name
            );
            // The engine reports the call finished as a failure, and this is
            // the text that failure carries: no executor ran, so nothing else
            // records it.
            self.activity.refused(call.call_id, &reason);
            return Ok(Interception::RefuseCall { reason });
        }
        Ok(Interception::Continue)
    }
}
