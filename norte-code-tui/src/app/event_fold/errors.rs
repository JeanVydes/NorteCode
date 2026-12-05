//! Error, budget, question, and model-change events.

use norte_code_wire::ServerEventKind;

use crate::ui;
use crate::ui_model::{TurnState, UiModel};

use super::{notice, toast};

/// Handle the failure-ish arms of the stream; `true` when one applied.
pub(in crate::app) fn fold_error_event(
    kind: &ServerEventKind,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) -> bool {
    match kind {
        ServerEventKind::Error(error)
            if error.code == norte_code_wire::ErrorCode::ReplayUnavailable =>
        {
            notice(tree, error.message.clone(), ui::Tone::Warn)
        }
        ServerEventKind::Error(error)
            if error.message.starts_with("RAEP sequence gap")
                || error.message.contains("fell behind and dropped") =>
        {
            // The reader resyncs on the next frame; not a turn failure.
            notice(
                tree,
                "stream skipped events · resyncing".to_owned(),
                ui::Tone::Neutral,
            )
        }
        ServerEventKind::Error(error) => stop_with_notice(
            tree,
            model,
            format!("host error · {}", error.message),
            ui::Tone::Error,
        ),
        ServerEventKind::BudgetExceeded(exceeded) => stop_with_notice(
            tree,
            model,
            format!(
                "budget exceeded · {:?} · {:.2}/{:.2} {:?} · {:?}",
                exceeded.scope, exceeded.spent, exceeded.limit, exceeded.unit, exceeded.action
            ),
            ui::Tone::Error,
        ),
        ServerEventKind::BudgetWarning(warning) => notice(
            tree,
            format!(
                "budget warning · {:?} · {:.2}/{:.2} {:?}",
                warning.scope, warning.spent, warning.limit, warning.unit
            ),
            ui::Tone::Warn,
        ),
        ServerEventKind::ModelQueued(queued) => notice(
            tree,
            format!("model queued · {} · {}", queued.provider, queued.model),
            ui::Tone::Neutral,
        ),
        ServerEventKind::ModelChanged(changed) => {
            fold_model_changed(tree, model, &changed.provider, &changed.model)
        }
        ServerEventKind::RetryScheduled(retry) => {
            if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                stream.push_retry(
                    format!("retry {} · {}", retry.attempt, retry.reason),
                    ui::Tone::Warn,
                );
            }
            true
        }
        ServerEventKind::RetryStarted(retry) => {
            if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                stream.push_retry(
                    format!("retry {} running", retry.attempt),
                    ui::Tone::Neutral,
                );
            }
            true
        }
        ServerEventKind::ReasoningDowngraded(downgraded) => notice(
            tree,
            format!(
                "reasoning {} → {} · {}",
                downgraded.from, downgraded.to, downgraded.reason
            ),
            ui::Tone::Warn,
        ),
        _ => false,
    }
}

/// Apply the host's confirmation that the session's model changed.
fn fold_model_changed(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    provider: &str,
    new_model: &str,
) -> bool {
    if let Some(active) = model.session().key.clone()
        && let Some(summary) = model
            .sessions
            .iter_mut()
            .find(|summary| summary.session_id == active.as_str())
    {
        summary.provider = Some(provider.to_owned());
        summary.model = Some(norte_code_wire::AgentRef {
            id: new_model.to_owned(),
            version: String::new(),
        });
    }
    model.session_mut().provider = Some(provider.to_owned());
    model.session_mut().model = Some(norte_code_wire::AgentRef {
        id: new_model.to_owned(),
        version: String::new(),
    });
    model.session_mut().pending_model = None;
    // The window held came from the previous model's stats, and this event
    // carries no new one: drop it so `effective_context` fills it from the
    // active model's catalogue entry.
    super::jobs::fold_model_changed(model);
    notice(
        tree,
        format!("model · {provider} · {new_model}"),
        ui::Tone::Neutral,
    )
}

fn stop_with_notice(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    text: String,
    tone: ui::Tone,
) -> bool {
    model.session_mut().turn = TurnState::Idle;
    toast(tree, &text, tone);
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.stop_thinking();
        stream.complete_running_tools();
        stream.push(ui::Item::Notice { text, tone });
    }
    true
}
