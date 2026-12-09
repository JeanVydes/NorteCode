//! Child listing and parent-question tools.

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use norte::{FnExecutor, ToolContext, ToolOutput};

use super::super::{
    AskDelegatorArgs, ListArgs, MAX_CHILD_STATE_FILTERS, MAX_LIST_CHILDREN, MAX_OPTION_CHARS,
    MAX_QUESTION_CHARS, MAX_QUESTION_OPTIONS, SharedChildren, SharedService, answer,
    child_state_reason, parent_key, phase_of, registered_child_state, service_of,
};
use crate::service::steering::Steered;
use crate::service::subagent_views::{DelegatorQuestion, ListedChild, ListedChildren};

/// The question as the delegator reads it in its own history.
///
/// It names the child and the question id, because the answer has to carry
/// both: `message_agent` addresses the child and matches the id.
fn delegator_question_text(
    child_session_id: &str,
    question_id: &str,
    question: &str,
    options: &[String],
) -> String {
    let mut text =
        format!("A subagent asks you a question (question id `{question_id}`).\n\n{question}\n");
    if !options.is_empty() {
        text.push_str("\nSuggested answers:\n");
        for option in options {
            text.push_str("- ");
            text.push_str(option);
            text.push('\n');
        }
    }
    let _ = write!(
        text,
        "\nAnswer it yourself with `message_agent`, passing `child_session_id` \
         `{child_session_id}` and `reply_to_question_id` set to the question id. \
         Your answer starts the child's next turn."
    );
    text
}

/// `list_agents` (RFC 8.2.7): the children a session has spawned.
pub(crate) struct ListAgents {
    children: SharedChildren,
    service: SharedService,
}

impl ListAgents {
    /// A lister over the shared child registry.
    pub(crate) fn new(children: SharedChildren, service: SharedService) -> Self {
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
        if let Some(states) = &args.state {
            if states.is_empty() || states.len() > MAX_CHILD_STATE_FILTERS {
                return Ok(ToolOutput::error(format!(
                    "INVALID_STATE_FILTER: provide 1 to {MAX_CHILD_STATE_FILTERS} child states, or omit `state` to include every state."
                )));
            }
            let mut unique_states = states.clone();
            unique_states.sort_by_key(|state| state.label());
            unique_states.dedup();
            if unique_states.len() != states.len() {
                return Ok(ToolOutput::error(
                    "DUPLICATE_STATE_FILTER: list each child state once, or omit duplicate values.",
                ));
            }
        }
        if let Some(limit) = args.limit
            && !(1..=MAX_LIST_CHILDREN).contains(&limit)
        {
            return Ok(ToolOutput::error(format!(
                "INVALID_LIMIT: list_agents.limit must be between 1 and {MAX_LIST_CHILDREN}; received {limit}. Omit it for the default."
            )));
        }
        let limit = args.limit.unwrap_or(MAX_LIST_CHILDREN);
        let mut items: Vec<ListedChild> = Vec::new();
        for child in self.children.of(&parent_key) {
            let phase = phase_of(&service, &child.child);
            let state = registered_child_state(&child, phase);
            if let Some(filter) = &args.state
                && !filter.contains(&state)
            {
                continue;
            }
            let title = service
                .lock_sessions()
                .get(&child.child)
                .and_then(|record| record.durable.title.clone())
                .unwrap_or_default();
            items.push(ListedChild {
                child_session_id: child.child.as_str().to_owned(),
                state,
                reason: child_state_reason(&child, phase),
                tool_call_id: child.tool_call_id.clone(),
                title,
                phase,
                last_result: child.last_result.clone(),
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
    service: SharedService,
}

pub(super) fn validate_ask_delegator_args(args: &AskDelegatorArgs) -> Option<String> {
    if args.question.trim().is_empty() {
        return Some("INVALID_QUESTION: question must contain non-whitespace text".to_owned());
    }
    let question_chars = args.question.chars().count();
    if question_chars > MAX_QUESTION_CHARS {
        return Some(format!(
            "QUESTION_TOO_LONG: question is {question_chars} characters; the limit is {MAX_QUESTION_CHARS}. Ask one concise question."
        ));
    }
    if let Some(options) = &args.options {
        if options.is_empty() || options.len() > MAX_QUESTION_OPTIONS {
            return Some(format!(
                "INVALID_OPTIONS: provide between 1 and {MAX_QUESTION_OPTIONS} options, or omit options"
            ));
        }
        for (index, option) in options.iter().enumerate() {
            let chars = option.chars().count();
            if option.trim().is_empty() || chars > MAX_OPTION_CHARS {
                return Some(format!(
                    "INVALID_OPTION: options[{index}] must contain non-whitespace text of at most {MAX_OPTION_CHARS} characters; received {chars}."
                ));
            }
        }
    }
    None
}

impl AskDelegator {
    /// A question asker that writes the pending question to the child session.
    pub(crate) fn new(service: SharedService) -> Self {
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
        if let Some(error) = validate_ask_delegator_args(&args) {
            return Ok(ToolOutput::error(error));
        }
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
            .and_then(|record| record.durable.delegation.parent_client.clone());
        let Some(parent) = parent else {
            return Ok(ToolOutput::error(
                "ask_delegator can only be used by a child agent",
            ));
        };
        let question_id = uuid::Uuid::new_v4().to_string();
        {
            let mut sessions = service.lock_sessions();
            let Some(record) = sessions.get_mut(&child) else {
                return Ok(ToolOutput::error("ask_delegator: child record disappeared"));
            };
            if record.live.pending_delegator_question_id.is_some() {
                return Ok(ToolOutput::error(
                    "DELEGATOR_QUESTION_PENDING: do not ask again; finish this turn while the original question is pending. The parent's correlated message will resume you.",
                ));
            }
            record.live.pending_delegator_question_id = Some(question_id.clone());
        }
        if let Err(error) = service.persist(&child).await {
            if let Some(record) = service.lock_sessions().get_mut(&child) {
                record.live.pending_delegator_question_id = None;
            }
            return Ok(ToolOutput::error(format!(
                "ask_delegator: could not persist question: {error}"
            )));
        }
        let options = args.options.unwrap_or_default();
        // The delegator answers questions, not the person: the question is
        // queued for the parent's steering, which appends it to the parent's
        // history as a user message at its next safe point. Appending never
        // moves the cached prefix, so the parent's prompt cache is kept.
        let parent_nid = service
            .lock_sessions()
            .get(&parent)
            .map(crate::service::session_record::SessionRecord::id);
        if let Some(parent_nid) = parent_nid {
            service.steering.push(
                parent_nid,
                Steered::new(
                    format!("question:{question_id}"),
                    delegator_question_text(child.as_str(), &question_id, &args.question, &options),
                    Vec::new(),
                    Vec::new(),
                )
                .from(norte_code_wire::MessageOrigin::ChildQuestion {
                    child_session_id: child.as_str().to_owned(),
                    question_id: question_id.clone(),
                }),
            );
        }
        Ok(ToolOutput::text(answer(&DelegatorQuestion {
            question_id,
            question: args.question,
            options,
            parent_session_id: parent.to_string(),
            instructions: "Return this question to the parent agent. The parent should reply to this child with message_agent; that reply starts the child's next turn.",
        })))
    }
}
