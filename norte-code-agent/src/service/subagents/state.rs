//! Reading a child's state from the session records.

use std::sync::{Arc, PoisonError, RwLock};

use norte::Cancellation;
use norte::id::SessionId;
use norte_code_wire::SessionKey;

use crate::service::Service;
use crate::service::subagents::child_state_label;
use crate::service::subagents::{MAX_CHILD_ID_CHARS, SubagentOutcome};
use futures_util::StreamExt;
use norte_code_wire::{MessageRole, ReplayedKind, ServerEvent, ServerEventKind};

pub(crate) fn parent_key(service: &Service, parent: SessionId) -> Option<SessionKey> {
    let sessions = service.lock_sessions();
    sessions
        .iter()
        .find(|(_, record)| record.id == parent)
        .map(|(key, _)| key.clone())
}

/// The child `id` as a `SessionKey`, or an error naming the bad id.
pub(crate) fn child_key(id: &SessionKey) -> Result<SessionKey, &'static str> {
    if id.as_str().trim().is_empty() {
        Err("child_session_id is required")
    } else if id.as_str().chars().count() > MAX_CHILD_ID_CHARS {
        Err("child_session_id exceeds the 128-character limit")
    } else {
        Ok(id.clone())
    }
}

/// The one text a tool gives when a child id is not one of its own.
pub(crate) fn child_not_found(id: &SessionKey) -> String {
    format!(
        "CHILD_NOT_FOUND: `{id}` is not a child spawned by this session. Use list_agents to find a child_session_id you own."
    )
}

/// A child a tool is about to act on, resolved from the call's context.
pub(crate) struct ResolvedChild {
    pub(crate) service: Arc<Service>,
    pub(crate) parent_key: SessionKey,
    pub(crate) child: SessionKey,
}

/// Resolves the parent session, the service and the child id of a call.
///
/// Every delegating tool starts with the same four checks, so they live here
/// once and the tools differ only in what they do next.
pub(crate) fn resolve_child(
    context: &norte::ToolContext,
    slot: &Arc<RwLock<Option<Arc<Service>>>>,
    tool: &str,
    id: &SessionKey,
) -> Result<ResolvedChild, norte::ToolOutput> {
    let (Some(parent), Some(service)) = (context.session, service_of(slot)) else {
        return Err(norte::ToolOutput::error(format!(
            "{tool} needs a client attached: a child belongs to a parent session"
        )));
    };
    let Some(parent_key) = parent_key(&service, parent) else {
        return Err(norte::ToolOutput::error(format!(
            "{tool}: parent session is unknown"
        )));
    };
    let child = match child_key(id) {
        Ok(child) => child,
        Err(error) => {
            return Err(norte::ToolOutput::error(format!(
                "INVALID_CHILD_ID: {error}"
            )));
        }
    };
    Ok(ResolvedChild {
        service,
        parent_key,
        child,
    })
}

/// The phase of a session, for `inspect_agent`'s `status` view.
pub(crate) fn phase_of(service: &Service, child: &SessionKey) -> Option<norte_code_wire::Phase> {
    service
        .lock_sessions()
        .get(child)
        .map(|record| record.phase)
}

pub(crate) fn registered_child_state(
    child: &crate::service::delegator::Child,
    phase: Option<norte_code_wire::Phase>,
) -> norte_code_wire::ChildState {
    if child.is_terminal() {
        return if child.is_failed() {
            norte_code_wire::ChildState::Failed
        } else {
            norte_code_wire::ChildState::Stopped
        };
    }
    // The phase is the live truth: a registry that still says idle while the
    // session streams must not make the child look free.
    phase.map_or_else(
        || {
            if child.is_finished() {
                norte_code_wire::ChildState::Idle
            } else {
                norte_code_wire::ChildState::Running
            }
        },
        child_state_label,
    )
}

/// Why a child stands where it does, for a report that lists its state.
///
/// A live child says what it is doing; a terminal one says why it ended, so
/// `failed` is never just a word the reader has to guess at.
pub(crate) fn child_state_reason(
    child: &crate::service::delegator::Child,
    phase: Option<norte_code_wire::Phase>,
) -> Option<String> {
    if child.is_terminal() {
        return Some(if child.is_failed() {
            match &child.last_error {
                Some(error) => format!("failed: {error}"),
                None => "failed: the child's turn ended with an error".to_owned(),
            }
        } else if child.turn_scoped {
            "stopped: its turn finished and it was scoped to that turn".to_owned()
        } else {
            "stopped: its parent ended it".to_owned()
        });
    }
    if child.is_finished() {
        return Some("idle: no turn in flight, and it can take another message".to_owned());
    }
    phase.map(|phase| format!("alive: phase {phase}"))
}

/// The service behind a delegating tool, when one is installed.
pub(crate) fn service_of(slot: &Arc<RwLock<Option<Arc<Service>>>>) -> Option<Arc<Service>> {
    slot.read().unwrap_or_else(PoisonError::into_inner).clone()
}

pub(crate) async fn run_session_message(
    service: &Arc<Service>,
    child: &SessionKey,
    text: String,
    cancel: Option<&Cancellation>,
) -> SubagentOutcome {
    let history_len = match service.session_history(child).await {
        Ok(history) => history.len(),
        Err(error) => return history_error(child, &error),
    };
    let request_id = service.next_auto_request_id();
    let mut stream = match service
        .start_turn(
            request_id,
            Some(child.clone()),
            Some(text),
            Vec::new(),
            None,
            false,
        )
        .await
    {
        Ok(stream) => stream,
        Err(error) => {
            return SubagentOutcome {
                text: error.to_string(),
                is_error: true,
                child: Some(child.clone()),
                output_schema_valid: None,
            };
        }
    };
    if let Some(parent) = service
        .lock_sessions()
        .get(child)
        .and_then(|record| record.parent_client.clone())
    {
        service.children.set_running(&parent, child);
    }
    let mut failed = false;
    let mut failure_details = Vec::new();
    let mut cancellation_requested = false;
    let cancel_wait: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> =
        match cancel {
            Some(cancel) => Box::pin(cancel.cancelled()),
            None => Box::pin(std::future::pending()),
        };
    tokio::pin!(cancel_wait);
    loop {
        enum Next {
            Event(Box<ServerEvent>),
            End,
            Cancel,
        }
        let next = tokio::select! {
            event = stream.next() => match event {
                Some(event) => Next::Event(Box::new(event)),
                None => Next::End,
            },
            () = &mut cancel_wait, if !cancellation_requested => Next::Cancel,
        };
        match next {
            Next::Event(event) => {
                let Some(detail) = turn_error_detail(&event.kind) else {
                    continue;
                };
                failed = true;
                if !failure_details.contains(&detail) {
                    failure_details.push(detail);
                }
            }
            Next::End => break,
            Next::Cancel => {
                cancellation_requested = true;
                service.cancel_turn(child);
            }
        }
    }
    let text = match assistant_response_since(service, child, history_len).await {
        Ok(text) => text,
        Err(error) => {
            return SubagentOutcome {
                text: format!("could not read child history: {error}"),
                is_error: true,
                child: Some(child.clone()),
                output_schema_valid: None,
            };
        }
    };
    let no_assistant_response = text.is_empty();
    let text = format_child_turn_result(&text, &failure_details, cancellation_requested);
    SubagentOutcome {
        is_error: failed || cancellation_requested || no_assistant_response,
        text,
        child: Some(child.clone()),
        output_schema_valid: None,
    }
}

async fn assistant_response_since(
    service: &Service,
    child: &SessionKey,
    history_len: usize,
) -> Result<String, crate::ServiceError> {
    Ok(service
        .session_history(child)
        .await?
        .into_iter()
        .skip(history_len)
        .rev()
        .find_map(|(role, kind, text)| {
            (role == MessageRole::Assistant && kind == ReplayedKind::Text).then_some(text)
        })
        .unwrap_or_default())
}

fn turn_error_detail(kind: &ServerEventKind) -> Option<String> {
    match kind {
        ServerEventKind::Error(error) => Some(format!("{}: {}", error.code, error.message)),
        _ => None,
    }
}

fn format_child_turn_result(
    assistant_text: &str,
    failure_details: &[String],
    cancellation_requested: bool,
) -> String {
    if !failure_details.is_empty() {
        let errors = failure_details.join("\n");
        return if assistant_text.is_empty() {
            format!("child turn failed:\n{errors}")
        } else {
            format!("child turn failed:\n{errors}\n\nPartial child response:\n{assistant_text}")
        };
    }
    if cancellation_requested {
        return if assistant_text.is_empty() {
            "child turn cancelled".to_owned()
        } else {
            format!("child turn cancelled\n\nPartial child response:\n{assistant_text}")
        };
    }
    if assistant_text.is_empty() {
        return "child turn finished without an assistant message".to_owned();
    }
    assistant_text.to_owned()
}

#[cfg(test)]
#[path = "../../../tests/unit/service/subagents/state.rs"]
mod tests;

fn history_error(child: &SessionKey, error: &impl std::fmt::Display) -> SubagentOutcome {
    SubagentOutcome {
        text: format!("could not read child history: {error}"),
        is_error: true,
        child: Some(child.clone()),
        output_schema_valid: None,
    }
}
