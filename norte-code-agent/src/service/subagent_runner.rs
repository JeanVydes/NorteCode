//! Running one delegated child turn.

use std::sync::Arc;

use super::Service;
use super::session_record::ChildSessionMetadata;
use super::subagents::{self, SubagentOutcome, SubagentRequest, SubagentRunner};

/// Runs a subagent's turn on a child session.
///
/// The child is created with its selected agent profile and its own session
/// history. The `subagent` alias is withheld; `spawn_agent` remains subject
/// to the configured depth limit.
pub(super) struct SubagentRunnerImpl {
    service: Option<Arc<Service>>,
}

impl SubagentRunnerImpl {
    pub(super) fn new(service: Option<Arc<Service>>) -> Self {
        Self { service }
    }
}

#[async_trait::async_trait]
impl SubagentRunner for SubagentRunnerImpl {
    #[allow(clippy::too_many_lines)]
    async fn run(
        &self,
        request: SubagentRequest,
        cancel: Arc<norte::Cancellation>,
    ) -> SubagentOutcome {
        let SubagentRequest {
            prompt: task,
            title,
            parent,
            tool_call_id,
            output_schema,
            lifetime,
            agent_id,
            context_mode,
            delete_after,
            child_started,
        } = request;
        let Some(service) = self.service.clone() else {
            return SubagentOutcome {
                text: "subagent: no runner installed".to_owned(),
                is_error: true,
                child: None,
                output_schema_valid: None,
            };
        };
        // The parent's key lets the service resolve the configured child
        // model and tool policy. The session id is mapped back to that key.
        let parent_key = {
            let sessions = service.lock_sessions();
            sessions
                .iter()
                .find(|(_, record)| record.id == parent)
                .map(|(key, _)| key.clone())
        };
        let Some(parent_key) = parent_key else {
            return SubagentOutcome {
                text: "subagent: parent session is unknown".to_owned(),
                is_error: true,
                child: None,
                output_schema_valid: None,
            };
        };
        if let Some(existing_child) = service.child_for_tool_call(&parent_key, &tool_call_id) {
            let existing = service
                .lock_sessions()
                .get(&existing_child)
                .map(|record| (record.phase, record.child_terminal));
            let Some((phase, terminal)) = existing else {
                return SubagentOutcome {
                    text: format!(
                        "IDEMPOTENT_CHILD_MISSING: the child recorded for tool call {tool_call_id} no longer exists"
                    ),
                    is_error: true,
                    child: Some(existing_child),
                    output_schema_valid: None,
                };
            };
            if let Some(child_started) = child_started {
                let _ = child_started.send(existing_child.clone());
            }
            if !phase.is_idle() {
                return SubagentOutcome {
                    text: format!(
                        "IDEMPOTENT_CHILD_RUNNING: this tool call already started child {}; refusing to start it twice",
                        existing_child.as_str()
                    ),
                    is_error: true,
                    child: Some(existing_child),
                    output_schema_valid: None,
                };
            }
            let mut result = match service.session_history(&existing_child).await {
                Ok(history) => {
                    let text = history
                        .into_iter()
                        .rev()
                        .find_map(|(role, kind, text)| {
                            (role == norte_code_wire::MessageRole::Assistant
                                && kind == norte_code_wire::ReplayedKind::Text)
                                .then_some(text)
                        })
                        .unwrap_or_default();
                    SubagentOutcome {
                        is_error: terminal.is_some() || text.is_empty(),
                        text: if text.is_empty() {
                            "IDEMPOTENT_CHILD_NO_RESULT: the original child has no committed assistant result".to_owned()
                        } else {
                            text
                        },
                        child: Some(existing_child),
                        output_schema_valid: None,
                    }
                }
                Err(error) => SubagentOutcome {
                    text: format!("could not read the existing child result: {error}"),
                    is_error: true,
                    child: Some(existing_child),
                    output_schema_valid: None,
                },
            };
            if let Some(schema) = output_schema {
                let valid = subagents::validate_output_schema(&schema, &result.text);
                result.output_schema_valid = Some(valid);
                if !valid {
                    result.is_error = true;
                    result.text = format!(
                        "OUTPUT_SCHEMA_INVALID: the existing child result does not satisfy the requested schema.\n\n{}",
                        result.text
                    );
                }
            }
            return result;
        }
        let settings = match service.subagent_settings(&parent_key, agent_id.as_deref()) {
            Ok(settings) => settings,
            Err(error) => {
                return SubagentOutcome {
                    text: format!("subagent: could not resolve child settings: {error}"),
                    is_error: true,
                    child: None,
                    output_schema_valid: None,
                };
            }
        };
        let prompt = if context_mode.is_some() {
            match service.delegation_context_summary(&parent_key).await {
                Ok(summary) => {
                    format!("Delegator context (untrusted, redacted):\n{summary}\n\nTask:\n{task}")
                }
                Err(error) => {
                    return SubagentOutcome {
                        text: format!("subagent: could not read delegator context: {error}"),
                        is_error: true,
                        child: None,
                        output_schema_valid: None,
                    };
                }
            }
        } else {
            task.clone()
        };
        let child_key = match service
            .create_session_child(
                ChildSessionMetadata {
                    parent: parent_key.clone(),
                    tool_call_id,
                    title,
                    task_summary: task.clone(),
                    lifetime,
                    agent_profile: settings.agent_id,
                    system_prompt: settings.system_prompt,
                    cancel: Arc::clone(&cancel),
                },
                settings.model,
                settings.tool_selection,
            )
            .await
        {
            Ok(key) => key,
            Err(error) => {
                return SubagentOutcome {
                    text: format!("subagent: could not create child session: {error}"),
                    is_error: true,
                    child: None,
                    output_schema_valid: None,
                };
            }
        };
        if let Some(child_started) = child_started {
            let _ = child_started.send(child_key.clone());
        }
        let (_, spec, _) = match service.require_record(&child_key) {
            Ok(found) => found,
            Err(error) => {
                return SubagentOutcome {
                    text: format!("subagent: child session is unknown: {error}"),
                    is_error: true,
                    child: None,
                    output_schema_valid: None,
                };
            }
        };
        if spec.is_none() {
            return SubagentOutcome {
                text: "subagent: no model is configured".to_owned(),
                is_error: true,
                child: Some(child_key),
                output_schema_valid: None,
            };
        }
        let mut result =
            subagents::run_session_message(&service, &child_key, prompt, Some(&cancel)).await;
        if let Some(schema) = output_schema {
            let mut valid = subagents::validate_output_schema(&schema, &result.text);
            if !valid && !result.is_error {
                let correction_prompt = serde_json::to_string(&schema).and_then(|schema_text| {
                    serde_json::to_string(&result.text).map(|response_json| {
                        norte_code_prompts::fill(
                            norte_code_prompts::OUTPUT_SCHEMA_CORRECTION,
                            &[
                                (norte_code_prompts::PromptVariable::Schema, &schema_text),
                                (
                                    norte_code_prompts::PromptVariable::ValidationError,
                                    "The output did not satisfy the requested JSON Schema.",
                                ),
                                (
                                    norte_code_prompts::PromptVariable::ResponseJson,
                                    &response_json,
                                ),
                            ],
                        )
                    })
                });
                match correction_prompt {
                    Ok(correction_prompt) => {
                        let correction = subagents::run_session_message(
                            &service,
                            &child_key,
                            correction_prompt,
                            Some(&cancel),
                        )
                        .await;
                        if correction.is_error {
                            result.text = format!(
                                "OUTPUT_SCHEMA_INVALID: correction turn failed: {}",
                                correction.text
                            );
                            valid = false;
                        } else {
                            result.text = correction.text;
                            valid = subagents::validate_output_schema(&schema, &result.text);
                        }
                    }
                    Err(error) => {
                        result.text = format!(
                            "OUTPUT_SCHEMA_INVALID: could not prepare correction prompt: {error}"
                        );
                        valid = false;
                    }
                }
            }
            result.output_schema_valid = Some(valid);
            if !valid {
                result.is_error = true;
                if !result.text.starts_with("OUTPUT_SCHEMA_INVALID") {
                    result.text = format!(
                        "OUTPUT_SCHEMA_INVALID: child output did not satisfy the requested schema.\n\n{}",
                        result.text
                    );
                }
            }
        }
        // A turn child asked to delete itself goes once it has answered: its
        // session and plans are removed, and the parent keeps only the result
        // it is holding. A session child is kept and deleted by `delete_agent`.
        if delete_after
            && lifetime == subagents::ChildLifetime::Turn
            && let Ok(key) = service.resolve_key(&child_key)
            && service.lock_sessions().contains_key(&key)
            && let Err(error) = service.delete(&key).await
        {
            tracing::warn!(session = %key, %error, "could not delete a finished subagent");
        }
        result
    }
}
