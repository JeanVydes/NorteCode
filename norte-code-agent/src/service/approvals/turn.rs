//! Only restrictions, never authority expansion. Each turn record weakly
//! references the exact admission and cannot apply to another turn or restart.
use super::super::turn_coordinator::Admission;
use super::{Rule, evaluation::Subject};
use crate::service::{Service, ServiceError};
use norte::id::{Digest, SessionId, ToolName};
use norte_code_wire::SessionKey;
use std::collections::BTreeMap;
use std::sync::Weak;

const MAX_TURN_RESTRICTIONS: usize = 256;

/// Extra restriction the host may impose for the remainder of an active turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnRestriction {
    /// Request a fresh invocation-specific confirmation.
    Ask,
    /// Prohibit the operation.
    Deny,
}

impl From<TurnRestriction> for Rule {
    fn from(value: TurnRestriction) -> Self {
        match value {
            TurnRestriction::Ask => Self::Ask,
            TurnRestriction::Deny => Self::Deny,
        }
    }
}

struct Entry {
    turn: u64,
    lease: Weak<Admission>,
    rules: BTreeMap<(String, Option<Digest>), Rule>,
}

impl Entry {
    fn active(&self) -> bool {
        self.lease
            .upgrade()
            .is_some_and(|lease| lease.is_running(self.turn))
    }
}

#[derive(Default)]
pub(super) struct TurnRules(BTreeMap<SessionId, Entry>);

impl TurnRules {
    pub(super) fn evaluate(&self, s: &Subject<'_>) -> Option<Rule> {
        let entry = self.0.get(&s.session)?;
        if s.turn != Some(entry.turn) || !entry.active() {
            return None;
        }
        entry
            .rules
            .iter()
            .filter(|((tool, args), _)| {
                *tool == s.identity.key && (args.is_none() || args == &s.arguments)
            })
            .map(|(_, rule)| *rule)
            .max()
    }
}

impl Service {
    /// Narrows a registered operation for the exact active turn of this
    /// session. An optional digest restricts only calls with those exact
    /// canonical arguments. No caller-provided path establishes a scope.
    /// This trusted host API does not issue reusable allows.
    ///
    /// # Errors
    /// Fails for a stale turn, unknown tool, or exhausted rule budget.
    pub fn restrict_active_turn(
        &self,
        key: &SessionKey,
        turn: u64,
        name: &ToolName,
        arguments: Option<Digest>,
        restriction: TurnRestriction,
    ) -> Result<(), ServiceError> {
        let (sid, _, _) = self.require_record(key)?;
        let profile = self.profile_for_session(key)?;
        let (_, ids) =
            self.registered_tools(&self.tool_selection_for(Some(key)), Some(key), &profile)?;
        let identity = ids.get(name).ok_or_else(|| {
            ServiceError::Approval("tool is not registered for this session".to_owned())
        })?;
        let lease = self
            .turns
            .active_lease(key, turn)
            .ok_or_else(|| ServiceError::Approval("turn is not active".to_owned()))?;
        let mut state = self.approval_rules.dynamic();
        state.turns.0.retain(|_, entry| entry.active());
        let entry = state.turns.0.entry(sid).or_insert_with(|| Entry {
            turn,
            lease,
            rules: BTreeMap::new(),
        });
        if entry.turn != turn || !entry.active() || entry.rules.len() >= MAX_TURN_RESTRICTIONS {
            return Err(ServiceError::Approval(
                "turn changed or rule budget reached".to_owned(),
            ));
        }
        entry
            .rules
            .entry((identity.key.clone(), arguments))
            .and_modify(|rule| *rule = (*rule).max(restriction.into()))
            .or_insert_with(|| restriction.into());
        state.revision = state.revision.saturating_add(1);
        Ok(())
    }
}
