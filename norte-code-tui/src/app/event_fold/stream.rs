//! Turn and tool events that drive the transcript stream.

use norte_code_wire::ServerEventKind;

use crate::client::UiCommand;
use crate::diff::{EditArgs, preview};
use crate::shell::ShellArgs;
use crate::tool_kind::ToolKind;
use crate::ui;
use crate::ui_model::{TurnState, UiModel};

use super::notice;

#[allow(clippy::too_many_lines)]
pub(in crate::app) fn fold_turn_event(
    kind: &ServerEventKind,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
) {
    if let ServerEventKind::AttachmentState(snapshot) = kind {
        let session = model.session_mut();
        if snapshot.revoked {
            if session.client_id == snapshot.client_id {
                session.control_mode = snapshot.mode.clone();
            }
            return;
        }
        if snapshot.client_id.is_some() {
            session.client_id.clone_from(&snapshot.client_id);
        }
        session.control_mode = snapshot.mode.clone();
        if let Some(turn) = snapshot.active_turn.clone() {
            resume_turn(tree, model, turn);
        } else if model.session().active_turn.is_some() || model.session().turn.is_active() {
            finish_turn(tree, model, commands, None);
        }
        return;
    }
    match kind {
        ServerEventKind::TurnFinished(finished) => {
            model
                .session_mut()
                .detached_job_turns
                .remove(&finished.turn);
        }
        ServerEventKind::TurnStopped(_) => {
            if let Some(turn) = model
                .session()
                .active_turn
                .as_ref()
                .and_then(|active| crate::ui::parse_turn(Some(&active.id)))
            {
                model.session_mut().detached_job_turns.remove(&turn);
            }
        }
        _ => {}
    }
    if let ServerEventKind::TurnStarted { .. } = kind {
        model.session_mut().session_phase = None;
        model.session_mut().turn = TurnState::Connecting;
        if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
            stream.start_thinking();
        }
        return;
    }
    if let ServerEventKind::InputAccepted(accepted) = kind {
        model.session_mut().session_phase = None;
        model.session_mut().turn = TurnState::Connecting;
        model.session_mut().active_turn = Some(crate::ui_model::ActiveTurn {
            id: accepted.turn_id.clone(),
        });
        if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
            stream.start_thinking();
        }
        return;
    }
    if let ServerEventKind::TurnActive(active) = kind {
        model.session_mut().session_phase = None;
        resume_turn(tree, model, active.turn.clone());
        return;
    }
    if let ServerEventKind::TurnPhase(phase_event) = kind {
        model.session_mut().session_phase = None;
        if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
            stream.set_phase(Some(phase_event.phase));
        }
        model.session_mut().turn = match phase_event.phase {
            norte_code_wire::TurnPhaseName::Queued | norte_code_wire::TurnPhaseName::Started => {
                TurnState::Connecting
            }
            norte_code_wire::TurnPhaseName::CallingProvider => TurnState::Thinking,
            norte_code_wire::TurnPhaseName::Compacting => TurnState::Compacting,
            norte_code_wire::TurnPhaseName::Retrying => TurnState::Retrying,
            norte_code_wire::TurnPhaseName::Reasoning
            | norte_code_wire::TurnPhaseName::Responding
            | norte_code_wire::TurnPhaseName::PreparingTool => TurnState::Streaming,
            norte_code_wire::TurnPhaseName::ExecutingTool => TurnState::RunningTool,
            norte_code_wire::TurnPhaseName::AwaitingApproval => TurnState::AwaitingApproval,
        };
        return;
    }
    if let ServerEventKind::SteerApplied(applied) = kind {
        for (id, message) in applied.ids.iter().zip(&applied.messages) {
            // The person's own message is already in the transcript as they
            // typed it; only what they did not write is worth a notice.
            if id.starts_with("user:") || id.is_empty() {
                continue;
            }
            notice(
                tree,
                format!("{} · {message}", steer_origin(id)),
                ui::Tone::Neutral,
            );
        }
        return;
    }
    if let ServerEventKind::TurnFinished { .. } = kind {
        finish_turn(tree, model, commands, None);
    }
    if let ServerEventKind::TurnStopped(stopped) = kind {
        finish_turn(tree, model, commands, Some(&stopped.reason));
    }
}

pub(in crate::app) fn fold_tool_event(
    kind: &ServerEventKind,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
) {
    if let ServerEventKind::ToolStarted(started) = kind {
        fold_tool_started(
            &started.tool,
            &started.call_id,
            started.arguments.as_ref(),
            started.source.as_deref(),
            started.origin.as_ref(),
            tree,
            model,
        );
        return;
    }
    if let ServerEventKind::ToolOutput(output) = kind {
        if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
            stream.append_console_output(&output.call_id, &output.text, output.stream);
        }
        return;
    }
    if let ServerEventKind::ToolFinished(finished) = kind {
        fold_tool_finished(
            ToolCompletion {
                call_id: &finished.call_id,
                tool: &finished.tool,
                is_error: finished.is_error,
                detached: finished.detached,
                truncated: finished.truncated,
                output: finished.output.as_deref(),
                error: finished.error.as_deref(),
            },
            tree,
            model,
            commands,
        );
        return;
    }
    if let ServerEventKind::Delta(delta_event) = kind {
        fold_delta(&delta_event.delta, tree, model);
    }
}

/// Finish a tool row and refetch the rail as soon as a plan changes.
#[derive(Clone, Copy)]
struct ToolCompletion<'a> {
    call_id: &'a str,
    tool: &'a str,
    is_error: bool,
    detached: bool,
    truncated: bool,
    output: Option<&'a str>,
    error: Option<&'a str>,
}

fn fold_tool_finished(
    completion: ToolCompletion<'_>,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
) {
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.finish_tool(
            completion.call_id,
            norte_code_wire::ToolStatus::from_outcome(completion.detached, completion.is_error),
            completion.output,
            completion.error,
        );
        if completion.truncated {
            stream.push(ui::Item::Notice {
                text: format!("{} output was truncated by the host", completion.tool),
                tone: ui::Tone::Neutral,
            });
        }
        stream.start_thinking();
    }
    model.session_mut().turn = TurnState::Thinking;
    if completion.tool == "plan"
        && !completion.is_error
        && let Some(session) = model.session().key.clone()
        && let Some(commands) = commands.as_ref()
    {
        let _ = commands.try_send(UiCommand::RefreshRail(session));
    }
}

fn fold_tool_started(
    tool: &str,
    call_id: &str,
    arguments: Option<&serde_json::Value>,
    source: Option<&str>,
    origin: Option<&norte_code_wire::payload::PluginToolOrigin>,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) {
    model.session_mut().turn = TurnState::Streaming;
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        let edit = arguments
            .filter(|_| ToolKind::of(tool).is_edit())
            .and_then(|value| serde_json::from_value::<EditArgs>(value.clone()).ok());
        let shell =
            arguments.and_then(|value| serde_json::from_value::<ShellArgs>(value.clone()).ok());
        let command = shell.as_ref().and_then(ShellArgs::command);
        let target = arguments.and_then(|value| {
            value
                .get("path")
                .or_else(|| value.get("file"))
                .or_else(|| value.get("url"))
                .or_else(|| value.get("pattern"))
                .or_else(|| value.get("action"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        });
        let target = edit
            .as_ref()
            .and_then(|edit| edit.path.clone())
            .or(target)
            .or_else(|| command.map(str::to_owned));
        let target = crate::delegation::label(
            tool,
            arguments.unwrap_or(&serde_json::Value::Null),
            Some(model.default_agent_id()),
        )
        .or(target);
        let console = if ToolKind::of(tool).is_shell() {
            command.map(|command| {
                Box::new(
                    terminalui::components::console::Console::new(command)
                        .with_max_visible(6)
                        .with_output_preview()
                        .with_output_visible(model.preferences.show_tool_output),
                )
            })
        } else {
            None
        };
        let diff = edit.as_ref().and_then(|edit| preview(source, edit));
        let meta = diff.as_ref().map(|diff| {
            let (removed, added) = diff.counts();
            format!("+{added} −{removed}")
        });
        stream.push(ui::Item::Tool {
            call_id: call_id.to_owned(),
            name: tool.to_owned(),
            target,
            state: ui::ToolState::Running,
            expanded: model.preferences.show_tool_output,
            meta: origin
                .map(|origin| format!("plugin: {}", origin.plugin))
                .or(meta),
            diff,
            output: None,
            error: None,
            console,
        });
    }
}

fn fold_delta(delta: &norte_code_wire::Delta, tree: &mut terminalui::Tree, model: &mut UiModel) {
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

fn finish_turn(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    stopped: Option<&str>,
) {
    model.session_mut().session_phase = None;
    model.session_mut().turn = TurnState::Idle;
    model.session_mut().active_turn = None;
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.stop_thinking();
        stream.interrupt_running_tools();
        stream.finish_activity();
        if let Some(reason) = stopped {
            stream.push(ui::Item::Notice {
                text: format!("turn stopped · {reason}"),
                tone: ui::Tone::Warn,
            });
        }
    }
    if let Some(commands) = commands
        && let Some(session) = model.session().key.clone()
    {
        let _ = commands.try_send(UiCommand::RefreshRail(session));
        let _ = commands.try_send(UiCommand::Refresh);
    }
}

/// A short header for a message the host injected, read from the id it gave it.
///
/// The ids are the host's own names (`job:job-1`, `question:<uuid>`,
/// `subagent:job-2`), so the origin is already in them and no second field has
/// to travel to say it.
fn steer_origin(id: &str) -> String {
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
///
/// Without it a reopened session looked idle although the host kept working:
/// the turn's id was unknown, so `Esc` could not cancel it. An attach that
/// replays the turn's own events first has already set it, and the same id is
/// not set twice.
fn resume_turn(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    turn: norte_code_wire::ActiveTurnInfo,
) {
    let already = model
        .session()
        .active_turn
        .as_ref()
        .is_some_and(|active| active.id == turn.turn_id);
    if !already {
        model.session_mut().active_turn = Some(crate::ui_model::ActiveTurn { id: turn.turn_id });
    }
    model.session_mut().turn = match turn.phase {
        norte_code_wire::ActiveTurnPhase::Accepted => TurnState::Connecting,
        norte_code_wire::ActiveTurnPhase::CallingProvider => TurnState::Thinking,
        norte_code_wire::ActiveTurnPhase::Compacting => TurnState::Compacting,
        norte_code_wire::ActiveTurnPhase::Retrying => TurnState::Retrying,
        norte_code_wire::ActiveTurnPhase::Reasoning
        | norte_code_wire::ActiveTurnPhase::Responding
        | norte_code_wire::ActiveTurnPhase::PreparingTool => TurnState::Streaming,
        norte_code_wire::ActiveTurnPhase::ExecutingTool => TurnState::RunningTool,
    };
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.start_thinking();
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/app/event_fold/stream.rs"]
mod tests;
