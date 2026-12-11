//! Event folding: server and client events become model and tree state.

#[path = "event_fold/children.rs"]
mod children;
#[path = "event_fold/client.rs"]
mod client;
#[path = "event_fold/errors.rs"]
mod errors;
#[path = "event_fold/history.rs"]
mod history;
#[path = "event_fold/jobs.rs"]
mod jobs;
#[path = "event_fold/runtime.rs"]
mod runtime;
#[path = "event_fold/stream.rs"]
mod stream;

use norte_code_wire::ServerEventKind;

use crate::attachment::{AttachmentNotice, NoticeTone};
use crate::client::UiCommand;
use crate::ui;
use crate::ui_model::UiModel;

pub(in crate::app) use client::drain_server_events;
#[cfg(test)]
pub(in crate::app) use client::fold_upload_event;

mod attachment_state;
use errors::fold_error_event;
use runtime::fold_runtime_event;
use stream::{fold_tool_event, fold_turn_event};

pub(in crate::app) fn fold(
    event: &norte_code_client::DecodedEvent,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
) {
    if attachment_state::outdated(&event.kind, event.turn_id.as_ref(), model.session()) {
        return;
    }
    if fold_error_event(&event.kind, tree, model) {
        return;
    }
    if let ServerEventKind::SessionPhaseChanged(changed) = &event.kind {
        update_phase(changed, model);
        return;
    }
    match &event.kind {
        kind @ (ServerEventKind::TurnStarted { .. }
        | ServerEventKind::AttachmentState { .. }
        | ServerEventKind::InputAccepted { .. }
        | ServerEventKind::TurnActive { .. }
        | ServerEventKind::SteerApplied { .. }
        | ServerEventKind::TurnPhase { .. }
        | ServerEventKind::TurnFinished { .. }
        | ServerEventKind::TurnStopped { .. }) => {
            fold_turn_event(kind, event.turn_id.as_ref(), tree, model, commands);
        }
        kind @ (ServerEventKind::ToolStarted { .. }
        | ServerEventKind::ToolOutput { .. }
        | ServerEventKind::ToolFinished { .. }
        | ServerEventKind::Delta { .. }) => {
            fold_tool_event(kind, tree, model, commands);
        }
        kind @ (ServerEventKind::PluginProgress { .. }
        | ServerEventKind::PluginChanged { .. }
        | ServerEventKind::PlanList { .. }
        | ServerEventKind::JobList { .. }
        | ServerEventKind::JobStarted { .. }
        | ServerEventKind::JobFinished { .. }
        | ServerEventKind::ChildSessionStarted { .. }
        | ServerEventKind::ChildSessionUpdated { .. }
        | ServerEventKind::SessionStats { .. }
        | ServerEventKind::RequestReconstructed { .. }
        | ServerEventKind::ModelChanged { .. }
        | ServerEventKind::CompactionStarted { .. }
        | ServerEventKind::CompactionFinished { .. }) => {
            fold_runtime_event(kind, tree, model);
        }
        ServerEventKind::HistoryPage(page) => {
            if page.earlier_history_unavailable
                && page.items.is_empty()
                && let Some(stream) = tree.find_mut::<ui::Transcript>("stream")
            {
                history::show_frontier(stream);
            }
        }
        ServerEventKind::HistoryRewound(_) => history::rewound(tree, model, commands.as_ref()),
        ServerEventKind::SessionTodos(todos) => {
            model.session_mut().todos.clone_from(&todos.todos);
        }
        ServerEventKind::SessionRenamed(renamed) => {
            fold_session_renamed(event.session.as_ref(), &renamed.title, model);
        }
        kind @ (ServerEventKind::PluginMessageInjected { .. }
        | ServerEventKind::PluginMessageRejected { .. }) => {
            fold_plugin_message_event(kind, tree);
        }
        ServerEventKind::Error { .. }
        | ServerEventKind::ModelQueued { .. }
        | ServerEventKind::RetryScheduled { .. }
        | ServerEventKind::RetryStarted { .. }
        | ServerEventKind::ReasoningDowngraded { .. }
        | ServerEventKind::SessionCreated { .. }
        | ServerEventKind::SessionList { .. }
        | ServerEventKind::SessionDeleted
        | ServerEventKind::SessionForked { .. }
        | ServerEventKind::MediaPartCompleted { .. }
        | ServerEventKind::Committed { .. }
        | ServerEventKind::MessageReplayed { .. }
        | ServerEventKind::ImportResult { .. }
        | ServerEventKind::SessionExportReady { .. }
        | ServerEventKind::ModelList { .. }
        | ServerEventKind::ToolList { .. }
        | ServerEventKind::PluginList { .. }
        | ServerEventKind::PluginCommandCompleted { .. }
        | ServerEventKind::McpList { .. }
        | ServerEventKind::SkillList { .. }
        | ServerEventKind::SkillsUpdated { .. }
        | ServerEventKind::Telemetry { .. }
        | ServerEventKind::TelemetryOverview { .. }
        | ServerEventKind::CostUpdated { .. }
        | ServerEventKind::CostNotReported { .. }
        | ServerEventKind::CatalogUpdated { .. }
        | ServerEventKind::CatalogDetail { .. }
        | ServerEventKind::JobProgressDelta { .. }
        | ServerEventKind::JobsStopped { .. }
        | ServerEventKind::DelegatorStateChanged { .. }
        | ServerEventKind::OutputPartStarted { .. }
        | ServerEventKind::OutputPartFinished { .. }
        | ServerEventKind::SecretSaved { .. }
        | ServerEventKind::SecretDeleted { .. }
        | ServerEventKind::SessionPhaseChanged { .. } => {}
    }
}

fn update_phase(changed: &norte_code_wire::SessionPhaseChanged, model: &mut UiModel) {
    // A phase frame names its turn: one for a turn that is no longer the
    // active one is late, and painting it would describe a turn that ended.
    let active = model.session().active_runtime_turn;
    let is_current_phase = match changed.turn {
        Some(turn) => active == Some(turn),
        None => model.session().active_turn.is_none(),
    };
    if is_current_phase {
        model.session_mut().session_phase = Some(changed.phase);
    }
}

fn fold_session_renamed(
    session: Option<&norte_code_wire::SessionKey>,
    title: &str,
    model: &mut UiModel,
) {
    let Some(session) = session else {
        return;
    };
    for summary in &mut model.sessions {
        if summary.session_id == session.as_str() {
            summary.title = Some(title.to_owned());
        }
    }
    if model.session().key.as_ref() == Some(session) {
        model.session_mut().title = Some(title.to_owned());
    }
}

fn fold_plugin_message_event(kind: &norte_code_client::ReceivedKind, tree: &mut terminalui::Tree) {
    match kind {
        ServerEventKind::PluginMessageInjected(injected) => notice(
            tree,
            format!(
                "plugin {} added a message with {} part(s)",
                injected.plugin_id.as_str(),
                injected.parts
            ),
            ui::Tone::Neutral,
        ),
        ServerEventKind::PluginMessageRejected(rejected) => notice(
            tree,
            format!(
                "plugin {} message rejected: {}",
                rejected.plugin_id.as_str(),
                rejected.reason.as_str()
            ),
            ui::Tone::Warn,
        ),
        _ => false,
    };
}

pub(in crate::app) fn push_attachment_notice(
    tree: &mut terminalui::Tree,
    notice: &AttachmentNotice,
) {
    let tone = match notice.tone() {
        NoticeTone::Warn => ui::Tone::Warn,
        NoticeTone::Error => ui::Tone::Error,
    };
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.push(ui::Item::Notice {
            text: notice.text(),
            tone,
        });
    }
}

pub(in crate::app) fn notice(tree: &mut terminalui::Tree, text: String, tone: ui::Tone) -> bool {
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.push(ui::Item::Notice { text, tone });
    }
    true
}

pub(in crate::app) fn toast(tree: &mut terminalui::Tree, text: &str, tone: ui::Tone) {
    use terminalui::components::toast::ToastKind;

    let kind = match tone {
        ui::Tone::Neutral => ToastKind::Info,
        ui::Tone::Warn => ToastKind::Warning,
        ui::Tone::Error => ToastKind::Destructive,
    };
    if let Some(host) = tree.find_mut::<ui::ToastHost>("toast") {
        host.show(kind, text.to_owned());
    }
}
