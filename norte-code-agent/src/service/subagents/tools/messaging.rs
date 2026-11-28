//! Child messaging tools.

use std::sync::Arc;

use async_trait::async_trait;
use norte::id::SessionId;
use norte::{FnExecutor, ToolContext, ToolOutput};
use norte_code_wire::{ChildState, SessionKey};

use super::super::{
    MessageArgs, MessageDelivery, QueueMessageError, RwLock, Service, SharedChildren, answer,
    child_key, parent_key, phase_of, schedule_child_turn, service_of,
};
use crate::service::steering::Steered;
use crate::service::subagent_views::{AcceptedMessage, HeldMessage};

const MAX_CHILD_MESSAGE_BYTES: usize = 262_144;
const MAX_CHILD_MESSAGE_PARTS: usize = 128;

/// `message_agent` (RFC 8.2.8): send a message to a child session.
///
/// `steer` (default) puts it in front of the request in flight; `queue`
/// makes it the child's next turn; `interrupt` cancels the child's turn
/// first. While the child's delegator is suspended the message is held,
/// and `held: true` says so.
pub(crate) struct MessageAgent {
    children: SharedChildren,
    service: Arc<RwLock<Option<Arc<Service>>>>,
}

impl MessageAgent {
    /// A messenger over the shared child registry.
    pub(crate) fn new(
        children: SharedChildren,
        service: Arc<RwLock<Option<Arc<Service>>>>,
    ) -> Self {
        Self { children, service }
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn deliver(
        &self,
        parent: SessionId,
        service: Arc<Service>,
        parent_key: SessionKey,
        child: SessionKey,
        text: String,
        delivery: MessageDelivery,
        reply_to_question_id: Option<String>,
    ) -> ToolOutput {
        let Some(registered) = self.children.get(&parent_key, &child) else {
            return ToolOutput::error(format!(
                "CHILD_NOT_FOUND: no child `{child}` under this session"
            ));
        };
        if registered.is_terminal() {
            return ToolOutput::error(format!("CHILD_NOT_ACTIVE: child `{child}` is terminal"));
        }
        let pending_question_id = service
            .lock_sessions()
            .get(&child)
            .and_then(|record| record.pending_delegator_question_id.clone());
        let (message, answered_question_id) = match (pending_question_id, reply_to_question_id) {
            (Some(expected), Some(actual)) if expected == actual => {
                if let Some(record) = service.lock_sessions().get_mut(&child) {
                    record.pending_delegator_question_id = None;
                }
                if let Err(error) = service.persist(&child).await {
                    if let Some(record) = service.lock_sessions().get_mut(&child) {
                        record.pending_delegator_question_id = Some(expected);
                    }
                    return ToolOutput::error(format!(
                        "message_agent: could not persist question reply: {error}"
                    ));
                }
                (
                    format!("Answer to your question {actual} from the parent agent:\n{text}"),
                    Some(expected),
                )
            }
            (Some(_), None) => {
                return ToolOutput::error(
                    "DELEGATOR_QUESTION_ID_REQUIRED: include the question ID from ask_delegator",
                );
            }
            (Some(_), Some(_)) => {
                return ToolOutput::error(
                    "DELEGATOR_QUESTION_MISMATCH: this child has a different question pending",
                );
            }
            (None, Some(_)) => {
                return ToolOutput::error(
                    "DELEGATOR_QUESTION_MISMATCH: this child has no question pending",
                );
            }
            (None, None) => (text, None),
        };
        if registered.suspended {
            return match service.hold_delegator_message(&child, message).await {
                Ok(held) => ToolOutput::text(answer(&HeldMessage {
                    accepted: true,
                    delivery,
                    held: true,
                    held_count: held,
                })),
                Err(error) => {
                    restore_pending_question(&service, &child, answered_question_id.as_deref())
                        .await;
                    ToolOutput::error(error.to_string())
                }
            };
        }
        let is_running = !registered.is_finished();
        if is_running && delivery == MessageDelivery::Steer {
            if phase_of(&service, &child) == Some(norte_code_wire::Phase::AwaitingTool) {
                restore_pending_question(&service, &child, answered_question_id.as_deref()).await;
                return ToolOutput::error("CHILD_NOT_ACTIVE: child is waiting for a tool decision");
            }
            let nid = match service.require_record(&child) {
                Ok((nid, _, _)) => nid,
                Err(error) => {
                    restore_pending_question(&service, &child, answered_question_id.as_deref())
                        .await;
                    return ToolOutput::error(format!("CHILD_NOT_FOUND: {error}"));
                }
            };
            service.steering.push(
                nid,
                Steered::new(
                    uuid::Uuid::new_v4().to_string(),
                    format!("Message from delegator:\n{message}"),
                    Vec::new(),
                    Vec::new(),
                ),
            );
            return ToolOutput::text(answer(&AcceptedMessage {
                accepted: true,
                delivery: MessageDelivery::Steer,
                child_state: ChildState::Running,
                held: false,
            }));
        }
        let start_worker = match self.children.queue_message(
            &parent_key,
            &child,
            format!("Message from delegator:\n{message}"),
        ) {
            Ok(start_worker) => start_worker,
            Err(QueueMessageError::NotFound | QueueMessageError::Terminal) => {
                restore_pending_question(&service, &child, answered_question_id.as_deref()).await;
                return ToolOutput::error(format!("CHILD_NOT_ACTIVE: child `{child}` is terminal"));
            }
            Err(QueueMessageError::MessageLimit) => {
                restore_pending_question(&service, &child, answered_question_id.as_deref()).await;
                return ToolOutput::error(
                    "CHILD_MESSAGE_QUEUE_FULL: at most 64 messages can wait for one child",
                );
            }
            Err(QueueMessageError::ByteLimit) => {
                restore_pending_question(&service, &child, answered_question_id.as_deref()).await;
                return ToolOutput::error(
                    "CHILD_MESSAGE_QUEUE_FULL: the child message queue has reached its 1 MiB limit",
                );
            }
        };
        if let Err(error) = service
            .persist_pending_child_messages(&parent_key, &child)
            .await
        {
            self.children
                .rollback_queued_message(&parent_key, &child, is_running);
            if let Err(rollback_error) = service
                .persist_pending_child_messages(&parent_key, &child)
                .await
            {
                tracing::error!(
                    %rollback_error,
                    child = %child,
                    "could not persist the rolled-back child message queue"
                );
            }
            restore_pending_question(&service, &child, answered_question_id.as_deref()).await;
            return ToolOutput::error(format!(
                "message_agent: could not persist queued message: {error}"
            ));
        }
        if is_running && delivery == MessageDelivery::Interrupt {
            if let Some(cancel) = &registered.cancel {
                cancel.cancel();
            }
            service.cancel_turn(&child);
        }
        if start_worker
            && let Some(message) = self.children.take_queued_message(&parent_key, &child)
        {
            schedule_child_turn(
                service,
                Arc::clone(&self.service),
                Arc::clone(&self.children),
                parent,
                child,
                message,
            );
        }
        ToolOutput::text(answer(&AcceptedMessage {
            accepted: true,
            delivery,
            child_state: ChildState::Running,
            held: false,
        }))
    }

    /// Turns the tool into a declaration the core registry accepts.
    pub(crate) fn into_declaration(self) -> norte::ToolDeclaration<MessageArgs> {
        norte::ToolDeclaration::new(
            "message_agent",
            norte_code_prompts::TOOL_MESSAGE_AGENT,
            Arc::new(self),
        )
    }
}

async fn restore_pending_question(
    service: &Service,
    child: &SessionKey,
    question_id: Option<&str>,
) {
    let Some(question_id) = question_id else {
        return;
    };
    if let Some(record) = service.lock_sessions().get_mut(child) {
        record.pending_delegator_question_id = Some(question_id.to_owned());
    }
    if let Err(error) = service.persist(child).await {
        tracing::error!(%error, child = %child, "could not restore a failed parent question reply");
    }
}

#[async_trait]
impl FnExecutor<MessageArgs, ToolOutput> for MessageAgent {
    async fn call(&self, _args: MessageArgs) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::error("message_agent needs a session"))
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        args: MessageArgs,
    ) -> norte::Result<ToolOutput> {
        let (Some(parent), Some(service)) = (context.session, service_of(&self.service)) else {
            return Ok(ToolOutput::error(
                "message_agent needs a client attached: a child belongs to a parent session",
            ));
        };
        let Some(parent_key) = parent_key(&service, parent) else {
            return Ok(ToolOutput::error(
                "message_agent: parent session is unknown",
            ));
        };
        let child = match child_key(&args.child_session_id) {
            Ok(child) => child,
            Err(error) => return Ok(ToolOutput::error(format!("INVALID_CHILD_ID: {error}"))),
        };
        let text = match message_text(&args.content) {
            Ok(text) => text,
            Err(error) => return Ok(ToolOutput::error(error)),
        };
        if text.trim().is_empty() {
            return Ok(ToolOutput::error(
                "INVALID_CONTENT: message text must contain non-whitespace text.",
            ));
        }
        if let Some(question_id) = args.reply_to_question_id.as_deref()
            && uuid::Uuid::parse_str(question_id).is_err()
        {
            return Ok(ToolOutput::error(
                "INVALID_QUESTION_ID: use the exact UUID returned by ask_delegator, or omit `reply_to_question_id` when this is not an answer.",
            ));
        }
        let delivery = args.delivery.unwrap_or_default();
        Ok(self
            .deliver(
                parent,
                service,
                parent_key,
                child,
                text,
                delivery,
                args.reply_to_question_id,
            )
            .await)
    }
}

pub(super) fn message_text(content: &serde_json::Value) -> Result<String, &'static str> {
    match content {
        serde_json::Value::String(text) if text.len() <= MAX_CHILD_MESSAGE_BYTES => {
            Ok(text.clone())
        }
        serde_json::Value::String(_) => Err("message_agent: text exceeds the 256 KiB limit"),
        serde_json::Value::Array(parts) => {
            if parts.len() > MAX_CHILD_MESSAGE_PARTS {
                return Err(
                    "message_agent: content has more than 128 parts; combine them into fewer text parts",
                );
            }
            let mut text = String::new();
            for part in parts {
                let Some(object) = part.as_object() else {
                    return Err(
                        "message_agent: each content part must be an object containing `text`",
                    );
                };
                if object.keys().any(|key| key != "text" && key != "type") {
                    return Err(
                        "message_agent: content parts accept only `type` and `text` fields",
                    );
                }
                if object
                    .get("type")
                    .is_some_and(|kind| kind.as_str() != Some("text"))
                {
                    return Err(
                        "message_agent: only `text` content parts are carried; use type `text`",
                    );
                }
                let Some(chunk) = part.get("text").and_then(serde_json::Value::as_str) else {
                    return Err("message_agent: each content part needs a string `text` field");
                };
                text.push_str(chunk);
                if text.len() > MAX_CHILD_MESSAGE_BYTES {
                    return Err("message_agent: text exceeds the 256 KiB limit");
                }
            }
            Ok(text)
        }
        _ => Err("message_agent: content must be a string or an array of text parts"),
    }
}
