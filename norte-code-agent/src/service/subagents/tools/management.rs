//! Child listing and parent-question tools.

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use norte::{FnExecutor, ToolContext, ToolOutput};

use super::super::{
    AskDelegatorArgs, ListArgs, Service, SharedChildren, answer, parent_key, phase_of,
    registered_child_state, service_of,
};
use crate::service::subagent_views::{DelegatorQuestion, ListedChild, ListedChildren};

/// `list_agents` (RFC 8.2.7): the children a session has spawned.
pub(crate) struct ListAgents {
    children: SharedChildren,
    service: Arc<RwLock<Option<Arc<Service>>>>,
}

impl ListAgents {
    /// A lister over the shared child registry.
    pub(crate) fn new(
        children: SharedChildren,
        service: Arc<RwLock<Option<Arc<Service>>>>,
    ) -> Self {
        Self { children, service }
    }

    /// Turns the tool into a declaration the core registry accepts.
    pub(crate) fn into_declaration(self) -> norte::ToolDeclaration<ListArgs> {
        norte::ToolDeclaration::new(
            "list_agents",
            norte_code_prompts::TOOL_LIST_AGENTS,
            Arc::new(self),
        )
    }
}

#[async_trait]
impl FnExecutor<ListArgs, ToolOutput> for ListAgents {
    async fn call(&self, _args: ListArgs) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::error("list_agents needs a session"))
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        args: ListArgs,
    ) -> norte::Result<ToolOutput> {
        let (Some(parent), Some(service)) = (context.session, service_of(&self.service)) else {
            return Ok(ToolOutput::error(
                "list_agents needs a client attached: a child belongs to a parent session",
            ));
        };
        let Some(parent_key) = parent_key(&service, parent) else {
            return Ok(ToolOutput::error("list_agents: parent session is unknown"));
        };
        let limit = args.limit.unwrap_or(100).clamp(1, 100);
        let mut items: Vec<ListedChild> = Vec::new();
        for child in self.children.of(&parent_key) {
            let phase = phase_of(&service, &child.child);
            let state = registered_child_state(&child, phase);
            if let Some(filter) = &args.state
                && !filter.contains(&state)
            {
                continue;
            }
            items.push(ListedChild {
                child_session_id: child.child.as_str().to_owned(),
                state,
                tool_call_id: child.tool_call_id.clone(),
            });
            if items.len() >= limit {
                break;
            }
        }
        let delegates = service.delegates_for(&parent_key);
        Ok(ToolOutput::text(answer(&ListedChildren {
            children: items,
            delegates,
        })))
    }
}

/// `ask_delegator` (RFC 8.2.9): return a question to the parent agent.
pub(crate) struct AskDelegator {
    service: Arc<RwLock<Option<Arc<Service>>>>,
}

impl AskDelegator {
    /// A question asker that writes the pending question to the child session.
    pub(crate) fn new(service: Arc<RwLock<Option<Arc<Service>>>>) -> Self {
        Self { service }
    }

    /// Turns the tool into a declaration the core registry accepts.
    pub(crate) fn into_declaration(self) -> norte::ToolDeclaration<AskDelegatorArgs> {
        norte::ToolDeclaration::new(
            "ask_delegator",
            norte_code_prompts::TOOL_ASK_DELEGATOR,
            Arc::new(self),
        )
    }
}

#[async_trait]
impl FnExecutor<AskDelegatorArgs, ToolOutput> for AskDelegator {
    async fn call(&self, _args: AskDelegatorArgs) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::error("ask_delegator needs a session"))
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        args: AskDelegatorArgs,
    ) -> norte::Result<ToolOutput> {
        let (Some(session), Some(service)) = (context.session, service_of(&self.service)) else {
            return Ok(ToolOutput::error(
                "ask_delegator requires a delegated child session",
            ));
        };
        let Some(child) = parent_key(&service, session) else {
            return Ok(ToolOutput::error("ask_delegator: child session is unknown"));
        };
        let parent = service
            .lock_sessions()
            .get(&child)
            .and_then(|record| record.parent_client.clone());
        let Some(parent) = parent else {
            return Ok(ToolOutput::error(
                "ask_delegator can only be used by a child agent",
            ));
        };
        if args.question.trim().is_empty() {
            return Ok(ToolOutput::error("ask_delegator: question is empty"));
        }
        let question_id = uuid::Uuid::new_v4().to_string();
        {
            let mut sessions = service.lock_sessions();
            let Some(record) = sessions.get_mut(&child) else {
                return Ok(ToolOutput::error("ask_delegator: child record disappeared"));
            };
            if record.pending_delegator_question_id.is_some() {
                return Ok(ToolOutput::error(
                    "DELEGATOR_QUESTION_PENDING: wait for the parent to answer the existing question",
                ));
            }
            record.pending_delegator_question_id = Some(question_id.clone());
        }
        if let Err(error) = service.persist(&child).await {
            if let Some(record) = service.lock_sessions().get_mut(&child) {
                record.pending_delegator_question_id = None;
            }
            return Ok(ToolOutput::error(format!(
                "ask_delegator: could not persist question: {error}"
            )));
        }
        let options = args.options.unwrap_or_default();
        Ok(ToolOutput::text(answer(&DelegatorQuestion {
            question_id,
            question: args.question,
            options,
            parent_session_id: parent.to_string(),
            instructions: "Return this question to the parent agent. The parent should reply to this child with message_agent; that reply starts the child's next turn.",
        })))
    }
}
