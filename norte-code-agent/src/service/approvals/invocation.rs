//! Per-registry bindings. Static policy is never copied into the engine.
use std::sync::Arc;

use super::super::tooling::ToolActivity;
use super::{ApprovalRules, PendingApproval, Rule, Subject, ToolIdentities};
use crate::runtime::authorization::{Claim, ExecutionPolicy, denied};
use norte::domain::part::ToolCallPart;
use norte::id::{Digest, SessionId};
use norte::{ToolName, ToolSpec};
use norte_code_plugin_api::tool_gate::{ToolChoiceGate, ToolOffer};
use uuid::Uuid;

pub(in crate::service) struct SessionPolicy {
    rules: Arc<ApprovalRules>,
    activity: Arc<ToolActivity>,
    identities: ToolIdentities,
    gates: Arc<[Arc<dyn ToolChoiceGate>]>,
    profile: String,
    registered_revision: u64,
    overlay: Option<norte_code_config::ApprovalsConfig>,
}

impl SessionPolicy {
    pub(in crate::service) fn new(
        rules: Arc<ApprovalRules>,
        activity: Arc<ToolActivity>,
        identities: ToolIdentities,
        profile: String,
        registered_revision: u64,
        overlay: Option<norte_code_config::ApprovalsConfig>,
    ) -> Self {
        Self {
            rules,
            activity,
            gates: Arc::default(),
            identities,
            profile,
            registered_revision,
            overlay,
        }
    }

    pub(in crate::service) fn with_tool_gates(
        mut self,
        gates: Vec<Arc<dyn ToolChoiceGate>>,
    ) -> Self {
        self.gates = gates.into();
        self
    }

    fn retained(
        gates: &[Arc<dyn ToolChoiceGate>],
        name: &ToolName,
        identity: &super::ToolIdentity,
    ) -> bool {
        let offer = if identity.builtin {
            ToolOffer::Builtin(name)
        } else {
            ToolOffer::External(name)
        };
        gates.iter().all(|gate| gate.retain(offer))
    }

    async fn admission(
        &self,
        session: SessionId,
        turn: u64,
        call: &ToolCallPart,
    ) -> Result<Claim, String> {
        let tool = self
            .identities
            .get(&call.name)
            .ok_or_else(|| denied(&call.name))?
            .clone();
        if !Self::retained(&self.gates, &call.name, &tool) {
            return Err(denied(&call.name));
        }
        let args = Digest::of_json(&call.arguments);
        let subject = Subject {
            session,
            turn: Some(turn),
            name: call.name.as_str(),
            identity: &tool,
            profile: Some(&self.profile),
            overlay: self.overlay.as_ref(),
            arguments: Some(args),
        };
        let evaluation = self.rules.evaluate(&subject);
        let revision = evaluation.config_revision;
        let epoch = evaluation.decision_revision;
        if revision != self.registered_revision {
            return Err("tool registration changed; request a fresh invocation".to_owned());
        }
        let expires = match evaluation.decision {
            Rule::Deny => return Err(denied(&call.name)),
            Rule::Allow => None,
            Rule::Ask => Some(
                self.rules
                    .pending
                    .ask(
                        session,
                        PendingApproval {
                            id: Uuid::new_v4(),
                            turn,
                            call: call.call_id,
                            name: call.name.to_string(),
                            identity: tool.key.clone(),
                            resource_generation: tool.generation,
                            arguments: super::pending::bounded_arguments(&call.arguments)?,
                            config_revision: revision,
                        },
                        || {
                            self.rules.config.active().revision() == revision
                                && self.rules.dynamic().revision == epoch
                        },
                    )
                    .await?,
            ),
        };
        let (id, name) = (call.call_id, call.name.clone());
        let overlay = self.overlay.clone();
        let profile = self.profile.clone();
        let rules = Arc::clone(&self.rules);
        let activity = Arc::clone(&self.activity);
        let gates = self.gates.clone();
        Ok(Box::new(move |actual_session, actual_turn, actual| {
            let current = rules.evaluate(&Subject {
                session,
                turn: Some(turn),
                name: name.as_str(),
                identity: &tool,
                profile: Some(&profile),
                overlay: overlay.as_ref(),
                arguments: Some(args),
            });
            let policy = current.decision;
            let bound = actual_session == session
                && actual_turn == turn
                && actual.call_id == id
                && actual.name == name
                && Digest::of_json(&actual.arguments) == args;
            let fresh = expires.as_ref().is_some_and(|consent| {
                consent.current()
                    && current.config_revision == revision
                    && current.decision_revision == epoch
            });
            if !bound
                || !Self::retained(&gates, &name, &tool)
                || current.config_revision != revision
                || policy == Rule::Deny
                || (expires.is_some() && !fresh)
                || (policy == Rule::Ask && !fresh)
            {
                let reason = denied(&name);
                activity.refused(id, &reason);
                return Err(reason);
            }
            tracing::debug!(%session,turn,call=%id,tool=%name,source=?current.source, config_revision=current.config_revision,decision_revision=current.decision_revision,fresh_consent=fresh,"tool dispatch admitted");
            Ok(())
        }))
    }
}

#[async_trait::async_trait]
impl ExecutionPolicy for SessionPolicy {
    fn filter(&self, session: SessionId, turn: u64, specs: &mut Vec<ToolSpec>) {
        let dynamic = self.rules.dynamic();
        let config = self.rules.config.active();
        specs.retain(|s| {
            self.identities.get(&s.name).is_some_and(|tool| {
                Self::retained(&self.gates, &s.name, tool)
                    && Subject {
                        session,
                        turn: Some(turn),
                        name: s.name.as_str(),
                        identity: tool,
                        profile: Some(&self.profile),
                        overlay: self.overlay.as_ref(),
                        arguments: None,
                    }
                    .evaluate(&config, &dynamic)
                    .decision
                        != Rule::Deny
            })
        });
    }

    async fn prepare(
        &self,
        session: SessionId,
        turn: u64,
        call: &ToolCallPart,
    ) -> Result<Claim, String> {
        let decision = self.admission(session, turn, call).await;
        if let Err(reason) = &decision {
            self.activity.refused(call.call_id, reason);
        }
        decision
    }
}
