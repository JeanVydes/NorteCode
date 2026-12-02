//! Client events: connection state, catalogue data, and channel draining.

use std::sync::Arc;

use crate::attachment::AttachmentNotice;
use crate::client::{ClientEvent, UiCommand};
use crate::ui;
use crate::ui_model::{SessionAttachmentState, TurnState, UiModel};

use super::super::DrainOutcome;
use super::super::input::apply_key_intent;
use super::history::{fold_history_event, fold_history_failure};
use super::{fold, push_attachment_notice, toast};

/// Apply what a background session's event changes, without stealing focus.
///
/// The reader is looking at another tab, so the event updates that session's
/// own state and, when a turn ends there, raises one toast naming it.
fn continue_after_background(
    model: &mut UiModel,
    tree: &mut terminalui::Tree,
    target: &norte_code_wire::SessionKey,
    event: &ClientEvent,
    finished: bool,
) {
    if matches!(event, ClientEvent::Detached { .. }) {
        model.registry.state_mut(target).attachment = SessionAttachmentState::Disconnected;
    } else if matches!(event, ClientEvent::Reconnected) {
        model.registry.state_mut(target).attachment = SessionAttachmentState::Attached;
    }
    if let ClientEvent::PluginWidgets(selection, views) = event
        && selection.selection.session.as_ref() == Some(target)
    {
        model.registry.state_mut(target).plugin_rail = Some((selection.clone(), views.clone()));
        return;
    }
    if let ClientEvent::Server(server) = event {
        let state = model.registry.state_mut(target);
        match &server.kind {
            norte_code_wire::ServerEventKind::TurnStarted { .. } => {
                state.turn = TurnState::Thinking;
            }
            norte_code_wire::ServerEventKind::TurnPhase { phase, .. } => {
                state.turn = match phase {
                    norte_code_wire::TurnPhaseName::Queued
                    | norte_code_wire::TurnPhaseName::CallingProvider => TurnState::Connecting,
                    norte_code_wire::TurnPhaseName::ExecutingTool => TurnState::Streaming,
                    norte_code_wire::TurnPhaseName::AwaitingApproval => TurnState::AwaitingAnswer,
                };
            }
            norte_code_wire::ServerEventKind::SessionRenamed { title } => {
                state.title = Some(title.clone());
            }
            _ => {}
        }
    }
    if finished {
        let title = model
            .registry
            .state(target)
            .and_then(|state| state.title.clone())
            .unwrap_or_else(|| target.as_str().to_owned());
        toast(
            tree,
            &format!("{title} finished its turn"),
            crate::ui::Tone::Neutral,
        );
    }
}

fn apply_attached(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    session: &norte_code_wire::SessionSummary,
    preserve_transcript: bool,
) -> bool {
    let title = session
        .title
        .clone()
        .unwrap_or_else(|| session.session_id.clone());
    let changed_session = model
        .session()
        .key
        .as_ref()
        .is_none_or(|active| active.as_str() != session.session_id);
    // Opening a session mounts it: its state is created on first sight, and
    // the conversation being left is parked so it comes back intact.
    //
    // The exception is a session created by the first message of a draft: what
    // is on screen is already that session's own optimistic message, so it
    // stays where it is instead of being parked under the draft's placeholder.
    let key = norte_code_wire::SessionKey::new(session.session_id.clone());
    let leaving = model.registry.focused().cloned();
    model.focus_session(&key);
    // The screen already holds this session's own optimistic message when the
    // host is confirming a draft's first send; only a real switch swaps.
    let same_screen = leaving.as_ref() == Some(&key) || preserve_transcript;
    if !same_screen {
        crate::app::swap_session_workspace(tree, model, leaving.as_ref());
    }
    // `session_mut()` is scoped to the focused registry entry. Apply server
    // metadata only after focusing the attached session, otherwise it updates
    // the session we just left while the new tab remains Disconnected.
    model.session_mut().attachment = SessionAttachmentState::Attached;
    model.session_mut().model.clone_from(&session.model);
    model.session_mut().provider.clone_from(&session.provider);
    model.session_mut().reasoning.clone_from(&session.reasoning);
    model.session_mut().is_subagent = session.parent_session_id.is_some();
    model.session_mut().pending_model = None;
    model.session_mut().pending_reasoning = None;
    model.session_mut().title = Some(title.clone());
    if changed_session {
        if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
            if !preserve_transcript {
                // Never show another session's content under this label.
                stream.clear_all();
            }
            stream.stop_thinking();
        }
        model.session_mut().active_turn = None;
        model.session_mut().turn = TurnState::Idle;
        model.session_mut().plans.clear();
        model.session_mut().todos.clear();
        model.session_mut().jobs.clear();
        model.session_mut().context = crate::context::ContextUsage::default();
        model.session_mut().question = None;
        model.cost = None;
    }
    true
}

fn apply_detached(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    reason: &crate::client_error::ClientError,
) -> bool {
    let reason = reason.to_string();
    model.session_mut().attachment = SessionAttachmentState::Failed {
        reason: reason.clone(),
    };
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.push(ui::Item::Notice {
            text: reason,
            tone: ui::Tone::Error,
        });
    }
    true
}

fn fold_catalog_event(event: &ClientEvent, model: &mut UiModel) -> bool {
    match event {
        ClientEvent::Models(models) => model.models.clone_from(models),
        ClientEvent::Plans(plans) => model.session_mut().plans.clone_from(plans),
        ClientEvent::Jobs(jobs) => model.session_mut().jobs.clone_from(jobs),
        ClientEvent::Telemetry(report) => {
            model.telemetry_usage = crate::session_stats::shared_by_session(&report.records);
            model.telemetry = Some(Arc::clone(report));
        }
        ClientEvent::CostSession(cost) | ClientEvent::CostGlobal(cost) => {
            model.cost = Some(cost.clone());
        }
        ClientEvent::Plugins(plugins) => model.plugins.clone_from(plugins),
        ClientEvent::PluginWidgets(selection, views) => {
            // The snapshot belongs to the session named in the selection, which
            // is not necessarily the one on screen.
            let Some(session) = selection.selection.session.clone() else {
                return false;
            };
            let state = model.registry.state_mut(&session);
            let rail = (selection.clone(), views.clone());
            if state.plugin_rail.as_ref() == Some(&rail) {
                return false;
            }
            state.plugin_rail = Some(rail);
        }
        ClientEvent::Catalog(catalog) => model.catalog = Some(catalog.clone()),
        ClientEvent::Agents(agents) => model.agents.clone_from(agents),
        _ => return false,
    }
    true
}

fn fold_host_event(event: &ClientEvent, model: &mut UiModel) {
    match event {
        ClientEvent::ServerInfo(info) => model.server_info = Some(info.clone()),
        ClientEvent::Liveness(live) => model.liveness = Some(live.clone()),
        ClientEvent::Readiness(ready) => model.readiness = Some(ready.clone()),
        ClientEvent::Quota(quota) => model.quota = Some(quota.clone()),
        _ => {}
    }
}

pub(in crate::app) fn fold_upload_event(event: &ClientEvent, tree: &mut terminalui::Tree) -> bool {
    match event {
        ClientEvent::Uploaded {
            attachment,
            receipt,
        } => {
            if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
                composer.insert_upload(attachment, receipt.clone());
            }
            true
        }
        ClientEvent::UploadFailed { reason } => {
            push_attachment_notice(
                tree,
                &AttachmentNotice::UploadFailed {
                    reason: reason.to_string(),
                },
            );
            true
        }
        _ => false,
    }
}

fn fold_secret_event(
    event: &ClientEvent,
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) -> bool {
    match event {
        ClientEvent::SecretSaved { provider } => {
            let intent = tree
                .find_mut::<ui::KeyPrompt>("key_prompt")
                .and_then(|prompt| {
                    let matches = prompt.provider() == Some(provider.as_str());
                    matches.then(|| prompt.saved()).flatten()
                });
            if let Some(intent) = intent {
                apply_key_intent(tree, commands, model, intent);
            }
            if let Some(commands) = commands.as_ref() {
                let _ = commands.try_send(UiCommand::RefreshViews);
            }
            true
        }
        ClientEvent::SecretSaveFailed { reason } => {
            if let Some(prompt) = tree.find_mut::<ui::KeyPrompt>("key_prompt") {
                let theme = model.preferences.catalog.theme(&model.preferences.theme);
                prompt.fail(reason.to_string(), theme.destructive);
            }
            true
        }
        ClientEvent::SecretDeleted { provider } => {
            ui::invalidate_key(provider);
            toast(
                tree,
                &format!("key removed for {provider}"),
                ui::Tone::Neutral,
            );
            if let Some(commands) = commands.as_ref() {
                let _ = commands.try_send(UiCommand::RefreshViews);
            }
            true
        }
        ClientEvent::SecretDeleteFailed { reason } => {
            toast(tree, &reason.to_string(), ui::Tone::Error);
            true
        }
        _ => false,
    }
}

fn fold_send_failure(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    reason: &crate::client_error::ClientError,
) {
    if matches!(reason, crate::client_error::ClientError::SendPrompt(_))
        && model.session().active_turn.is_none()
    {
        // The host refused the message, so no turn will ever end
        // the loading row the send opened.
        model.session_mut().turn = TurnState::Idle;
        if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
            stream.stop_thinking();
        }
    }
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.push(ui::Item::Notice {
            text: reason.to_string(),
            tone: ui::Tone::Error,
        });
    }
}

#[allow(clippy::too_many_lines)]
pub(in crate::app) fn drain_server_events(
    events: &mut Option<tokio::sync::mpsc::Receiver<ClientEvent>>,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) -> DrainOutcome {
    let Some(receiver) = events else {
        return DrainOutcome::default();
    };
    let mut changed = false;
    let mut count = 0usize;
    loop {
        let next_event = receiver.try_recv();
        if next_event.is_ok() {
            count += 1;
        }
        // Events arrive per session. The focused one folds as before; another
        // session's event still updates its own state and, when it means the
        // reader is needed, says so once without stealing the screen.
        let next_event = match next_event {
            Ok(ClientEvent::Session { target, event }) => {
                if model.session().key.as_ref() == Some(&target) {
                    Ok(*event)
                } else {
                    let finished = matches!(
                        event.as_ref(),
                        ClientEvent::Server(server)
                            if matches!(
                                server.kind,
                                norte_code_wire::ServerEventKind::TurnFinished { .. }
                                    | norte_code_wire::ServerEventKind::TurnStopped { .. }
                            )
                    );
                    continue_after_background(model, tree, &target, &event, finished);
                    continue;
                }
            }
            other => other,
        };
        match next_event {
            Ok(ClientEvent::Session { .. }) => {}
            Ok(ClientEvent::Attached {
                session,
                preserve_transcript,
            }) => {
                changed = apply_attached(tree, model, &session, preserve_transcript) || changed;
            }
            Ok(ClientEvent::Ready) => {
                model.session_mut().attachment = SessionAttachmentState::Ready;
                changed = true;
            }
            Ok(ClientEvent::Detached { reason }) => {
                changed = apply_detached(tree, model, &reason) || changed;
            }
            Ok(ClientEvent::Reconnected) => {
                model.session_mut().attachment = SessionAttachmentState::Attached;
                changed = true;
            }
            Ok(ClientEvent::ModelSelection {
                session,
                provider,
                model: model_id,
            }) => {
                let state = model.registry.state_mut(&session);
                state.model = Some(norte_code_wire::AgentRef {
                    id: model_id,
                    version: String::new(),
                });
                state.provider = Some(provider);
                state.pending_model = None;
                changed = true;
            }
            Ok(ClientEvent::Sessions(sessions)) => {
                model.sessions = sessions;
                changed = true;
            }
            Ok(ClientEvent::DraftStarted { model: selection }) => {
                // Keep the current conversation in its own tab/workspace. A
                // draft occupies the detached slot; starting it must not wipe
                // the session entry that happened to be focused.
                let leaving = model.registry.focused().cloned();
                // Change destination before swapping so the current session is
                // saved but not immediately restored over the new draft.
                model.unfocus_session();
                crate::app::swap_session_workspace(tree, model, leaving.as_ref());
                model.session_mut().key = None;
                model.session_mut().is_subagent = false;
                model.session_mut().pending_model = selection;
                model.session_mut().pending_reasoning = None;
                model.session_mut().model = None;
                model.session_mut().provider = None;
                model.session_mut().reasoning = None;
                model.session_mut().active_turn = None;
                model.session_mut().turn = TurnState::Idle;
                model.session_mut().plans.clear();
                model.session_mut().todos.clear();
                model.session_mut().jobs.clear();
                model.session_mut().context = crate::context::ContextUsage::default();
                model.session_mut().question = None;
                model.session_mut().title = None;
                model.session_mut().attachment = SessionAttachmentState::Ready;
                if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                    stream.clear_all();
                }
                if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
                    composer.clear_all();
                }
                changed = true;
            }
            Ok(ClientEvent::DataCleared) => {
                if let Some(overlay) = tree.find_mut::<ui::ClearDataOverlay>("clear_data_overlay") {
                    overlay.close();
                }
                if let Some(dock) = tree.find_mut::<ui::CommandDock>("command_dock") {
                    dock.show("Session data cleared", false);
                }
                model.sessions.clear();
                model.session_mut().key = None;
                model.session_mut().is_subagent = false;
                model.session_mut().pending_model = None;
                model.session_mut().pending_reasoning = None;
                model.session_mut().model = None;
                model.session_mut().provider = None;
                model.session_mut().reasoning = None;
                model.session_mut().active_turn = None;
                model.session_mut().turn = TurnState::Idle;
                model.session_mut().plans.clear();
                model.session_mut().todos.clear();
                model.session_mut().jobs.clear();
                model.telemetry = None;
                model.telemetry_usage = crate::session_stats::SharedUsage::default();
                model.cost = None;
                model.quota = None;
                model.session_mut().plugin_rail = None;
                model.session_mut().question = None;
                model.session_mut().context = crate::context::ContextUsage::default();
                model.session_mut().title = None;
                model.session_mut().attachment = SessionAttachmentState::Ready;
                if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                    stream.clear_all();
                }
                if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
                    composer.clear_all();
                }
                changed = true;
            }
            Ok(ClientEvent::Artifacts(session, result)) => {
                if model.session().key.as_ref() == Some(&session)
                    && let Some(overlay) =
                        tree.find_mut::<ui::ArtifactsOverlay>("artifacts_overlay")
                {
                    overlay.finish(&session, result);
                    changed = true;
                }
            }
            Ok(ClientEvent::PluginListLoaded(plugins)) => {
                model.plugins.clone_from(&plugins);
                if let Some(overlay) = tree.find_mut::<ui::PluginListOverlay>("plugin_list_overlay")
                {
                    overlay.loaded(plugins);
                }
                changed = true;
            }
            Ok(ClientEvent::PluginListFailed(reason)) => {
                if let Some(overlay) = tree.find_mut::<ui::PluginListOverlay>("plugin_list_overlay")
                {
                    overlay.fail(reason.to_string());
                }
                changed = true;
            }
            Ok(
                event @ (ClientEvent::Models(_)
                | ClientEvent::Plans(_)
                | ClientEvent::Jobs(_)
                | ClientEvent::Telemetry(_)
                | ClientEvent::CostSession(_)
                | ClientEvent::CostGlobal(_)
                | ClientEvent::Plugins(_)
                | ClientEvent::PluginWidgets(..)
                | ClientEvent::Catalog(_)
                | ClientEvent::Agents(_)),
            ) => {
                changed = fold_catalog_event(&event, model) || changed;
            }
            Ok(
                event @ (ClientEvent::ServerInfo(_)
                | ClientEvent::Liveness(_)
                | ClientEvent::Readiness(_)
                | ClientEvent::Quota(_)),
            ) => {
                fold_host_event(&event, model);
                changed = true;
            }
            Ok(ClientEvent::Forked { session }) => {
                if let Some(commands) = commands.as_ref() {
                    let _ = commands.try_send(UiCommand::OpenSession { session });
                }
            }
            Ok(ClientEvent::SendFailed { reason }) => {
                if matches!(reason, crate::client_error::ClientError::Compact(_))
                    && let Some(dock) = tree.find_mut::<ui::CommandDock>("command_dock")
                {
                    dock.finish_progress("Compaction failed");
                }
                fold_send_failure(tree, model, &reason);
                changed = true;
            }
            Ok(event @ (ClientEvent::Uploaded { .. } | ClientEvent::UploadFailed { .. })) => {
                changed = fold_upload_event(&event, tree) || changed;
            }
            Ok(
                event @ (ClientEvent::SecretSaved { .. }
                | ClientEvent::SecretSaveFailed { .. }
                | ClientEvent::SecretDeleted { .. }
                | ClientEvent::SecretDeleteFailed { .. }),
            ) => {
                changed = fold_secret_event(&event, tree, commands, model) || changed;
            }
            Ok(ClientEvent::Notice { text }) => {
                if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                    stream.push(ui::Item::Notice {
                        text,
                        tone: ui::Tone::Neutral,
                    });
                }
                changed = true;
            }
            Ok(ClientEvent::History(items)) => {
                changed = fold_history_event(tree, model, items) || changed;
            }
            Ok(ClientEvent::HistoryFailed { reason }) => {
                changed = fold_history_failure(tree, model, &reason) || changed;
            }
            Ok(ClientEvent::Server(event)) => {
                fold(&event, tree, model, commands);
                changed = true;
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                return DrainOutcome {
                    changed,
                    events: count,
                };
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                *events = None;
                return DrainOutcome {
                    changed,
                    events: count,
                };
            }
        }
    }
}
