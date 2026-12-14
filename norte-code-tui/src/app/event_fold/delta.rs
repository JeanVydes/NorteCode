//! Apply streamed assistant output without replacing the active turn.
use super::{TurnState, UiModel, notice, ui};
pub(super) fn fold_delta(
    delta: &norte_code_wire::Delta,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) {
    match delta {
        norte_code_wire::Delta::Text { text, .. } => {
            model.session_mut().turn = TurnState::Streaming;
            if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                stream.stop_thinking();
                stream.push_assistant_text(text, model.session().active_turn.as_ref());
            }
        }
        norte_code_wire::Delta::Reasoning { text, .. } => {
            if model.session().turn != TurnState::Streaming {
                model.session_mut().turn = TurnState::Thinking;
            }
            if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                stream.push_reasoning_text(text);
            }
        }
        norte_code_wire::Delta::Refusal { text, .. } => {
            notice(tree, format!("refusal · {text}"), ui::Tone::Warn);
        }
        _ => {}
    }
}

/// A short header for a message the host injected, read from the id it gave it.
///
/// The ids are the host's own names (`job:job-1`, `question:<uuid>`,
/// `subagent:job-2`), so the origin is already in them and no second field has
/// to travel to say it.
pub(super) fn steer_origin(id: &str) -> String {
    match id.split_once(':') {
        Some((kind, name)) => match kind {
            "job" => format!("job {name}"),
            "subagent" => format!("subagent {name}"),
            "question" => format!("question {name}"),
            other => format!("{other} {name}"),
        },
        None => "steering".to_owned(),
    }
}
