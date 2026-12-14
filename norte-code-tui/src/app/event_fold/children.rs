//! The subagents of the session: the rail's rows and the transcript's line.

use norte_code_wire::ServerEventKind;

use crate::session_state::SubagentRow;
use crate::ui_model::UiModel;

pub(in crate::app) fn fold_child_event(
    kind: &norte_code_client::ReceivedKind,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) {
    match kind {
        ServerEventKind::ChildSessionStarted(started) => {
            let state = model.session_mut();
            if !state
                .subagents
                .iter()
                .any(|row| row.session == started.child_session_id)
            {
                state.subagents.push(SubagentRow {
                    session: started.child_session_id.clone(),
                    agent: (!started.agent_id.is_empty()).then(|| started.agent_id.clone()),
                    title: (!started.task_summary.is_empty()).then(|| started.task_summary.clone()),
                    state: norte_code_wire::ChildState::Running,
                    phase: None,
                });
            }
        }
        ServerEventKind::ChildSessionUpdated(updated) => {
            fold_child_updated(updated, tree, model);
        }
        _ => {}
    }
}

fn fold_child_updated(
    updated: &norte_code_wire::payload::ChildSessionUpdated,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) {
    let result = updated
        .result
        .as_ref()
        .and_then(|result| result.get("summary"))
        .and_then(serde_json::Value::as_str);
    let state = model.session_mut();
    let previous = state
        .subagents
        .iter()
        .find(|row| row.session == updated.child_session_id)
        .map(|row| row.state);
    match state
        .subagents
        .iter_mut()
        .find(|row| row.session == updated.child_session_id)
    {
        Some(row) => {
            row.state = updated.state;
            if updated.phase.is_some() {
                row.phase = updated.phase;
            }
            if let Some(result) = result.filter(|result| !result.is_empty()) {
                row.title = Some(result.lines().next().unwrap_or_default().to_owned());
            }
        }
        None => state.subagents.push(SubagentRow {
            session: updated.child_session_id.clone(),
            agent: None,
            title: result.map(str::to_owned),
            state: updated.state,
            phase: updated.phase,
        }),
    }
    if !updated.state.is_terminal() || previous == Some(updated.state) {
        return;
    }
    // The rail holds the live state; the transcript keeps one line for the
    // end, because a finished child is part of what happened.
    let Some(stream) = tree.find_mut::<crate::ui::Transcript>("stream") else {
        return;
    };
    let short = updated
        .child_session_id
        .get(..8)
        .unwrap_or(&updated.child_session_id);
    let detail = result
        .map(|summary| summary.lines().next().unwrap_or_default().to_owned())
        .filter(|line| !line.is_empty())
        .unwrap_or_else(|| updated.reason.to_string());
    let tone = match updated.state {
        norte_code_wire::ChildState::Failed => crate::ui::Tone::Error,
        _ => crate::ui::Tone::Neutral,
    };
    stream.push(crate::ui::Item::Notice {
        text: format!("subagent {short} {} · {detail}", updated.state.label()),
        tone,
    });
}
