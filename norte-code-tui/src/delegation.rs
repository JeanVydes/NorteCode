//! What a delegation call's row shows next to its tool name.
//!
//! `spawn_agent` names no child yet, so its row shows the profile it spawns and
//! the first line of the task it was given. The calls that act on a child show
//! which child, and `message_agent` also shows the first line of the message.

/// The label for a delegation tool call, when the tool is one.
///
/// `default_agent` is the profile a spawn falls back to when the call names
/// none; the history replay passes nothing, because the call it replays always
/// recorded the profile it used.
pub(crate) fn label(
    tool: &str,
    arguments: &serde_json::Value,
    default_agent: Option<&str>,
) -> Option<String> {
    if !arguments.is_object() {
        return None;
    }
    match tool {
        "spawn_agent" => {
            let agent = arguments
                .get("agent_id")
                .and_then(serde_json::Value::as_str)
                .or(default_agent)
                .unwrap_or_default();
            let task = arguments
                .get("task")
                .and_then(serde_json::Value::as_str)
                .map(first_line)
                .unwrap_or_default();
            Some(join(agent, &task))
        }
        "message_agent" => {
            let child = arguments
                .get("child_session_id")
                .and_then(serde_json::Value::as_str)?;
            let text = arguments
                .get("content")
                .map(|content| first_line(&content_text(content)))
                .unwrap_or_default();
            Some(join(child, &text))
        }
        "wait_agent" | "stop_agent" | "delete_agent" | "inspect_agent" => arguments
            .get("child_session_id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        _ => None,
    }
}

/// Two parts joined by a dot, dropping the one that is empty.
fn join(head: &str, tail: &str) -> String {
    match (head.is_empty(), tail.is_empty()) {
        (true, _) => tail.to_owned(),
        (false, true) => head.to_owned(),
        (false, false) => format!("{head} · {tail}"),
    }
}

/// The first line of a text, trimmed and clipped to what a row can show.
fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let clipped: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        format!("{clipped}…")
    } else {
        clipped
    }
}

/// The text of a `message_agent` content argument.
///
/// It is a string, or an array of content parts where only the text ones carry
/// anything a row can show.
fn content_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(serde_json::Value::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

#[cfg(test)]
#[path = "../tests/unit/delegation.rs"]
mod tests;
