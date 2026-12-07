//! Client events: connection state, catalogue data, and channel draining.

use std::sync::Arc;

use crate::attachment::AttachmentNotice;
use crate::client::{ClientEvent, UiCommand};
use crate::session_workspace::SessionWorkspace;
use crate::ui;
use crate::ui_model::{SessionAttachmentState, TurnState, UiModel};

use super::super::DrainOutcome;
use super::super::input::apply_key_intent;
use super::history::{fold_history_event, fold_history_failure, fold_older_history};
use super::{fold, push_attachment_notice, toast};

fn fold_scoped_event(
    event: ClientEvent,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
) -> bool {
    match event {
        ClientEvent::Server(event) => {
            fold(&event, tree, model, commands);
            true
        }
        ClientEvent::History(items) => fold_history_event(tree, model, items),
        ClientEvent::OlderHistory(items) => fold_older_history(tree, items),
        ClientEvent::HistoryFailed { reason } => fold_history_failure(tree, model, &reason),
        ClientEvent::Children(children) => {
            model.session_mut().subagents = children
                .iter()
                .map(|child| crate::session_state::SubagentRow {
                    session: child.session_id.clone(),
                    agent: child.agent.clone(),
                    title: child.title.clone(),
                    state: child.state,
                    phase: None,
                })
                .collect();
            true
        }
        ClientEvent::Detached { reason } => apply_detached(tree, model, &reason),
        ClientEvent::Reconnecting => {
            model.session_mut().attachment = SessionAttachmentState::Connecting;
            true
        }
        ClientEvent::Reconnected => {
            model.session_mut().attachment = SessionAttachmentState::Attached;
            true
        }
        ClientEvent::SendFailed { reason } => {
            if matches!(reason, crate::client_error::ClientError::Compact(_))
                && let Some(session) = model.session().key.as_ref()
                && let Some(dock) = tree.find_mut::<ui::CommandDock>("command_dock")
            {
                dock.finish_progress_for_session(session.as_str(), "Compaction failed");
            }
            fold_send_failure(tree, model, &reason);
            true
        }
        ClientEvent::Uploaded { .. } | ClientEvent::UploadFailed { .. } => {
            fold_upload_event(&event, tree)
        }
        ClientEvent::Notice { text } => super::notice(tree, text, ui::Tone::Neutral),
        _ => fold_catalog_event(&event, model),
    }
}

fn fold_parked_event(
    model: &mut UiModel,
    tree: &mut terminalui::Tree,
    target: &norte_code_wire::SessionKey,
    event: ClientEvent,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
) -> bool {
    let Some(state) = model.registry.state(target) else {
        return false;
    };
    let previous_turn = state.turn;
    let previous_attachment = state.attachment.clone();
    let compaction_dock_message = match &event {
        ClientEvent::SendFailed { reason }
            if matches!(reason, crate::client_error::ClientError::Compact(_)) =>
        {
            Some("Compaction failed")
        }
        ClientEvent::Server(event) => match &event.kind {
            norte_code_wire::ServerEventKind::CompactionFinished(finished) => {
                Some(if finished.error.is_some() {
                    "Compaction failed"
                } else if finished.compacted {
                    "Context compacted"
                } else {
                    "Nothing to compact"
                })
            }
            _ => None,
        },
        _ => None,
    };
    let detached_job_turn = match &event {
        ClientEvent::Server(event) => {
            let state = model.registry.state_mut(target);
            match &event.kind {
                norte_code_wire::ServerEventKind::TurnFinished(finished) => {
                    state.detached_job_turns.remove(&finished.turn)
                }
                norte_code_wire::ServerEventKind::TurnStopped(_) => state
                    .active_turn
                    .as_ref()
                    .and_then(|turn| crate::ui::parse_turn(Some(&turn.id)))
                    .is_some_and(|turn| state.detached_job_turns.remove(&turn)),
                _ => false,
            }
        }
        _ => false,
    };
    let finished = previous_turn != TurnState::Idle
        && matches!(
            &event,
            ClientEvent::Server(event) if matches!(
                event.kind,
                norte_code_wire::ServerEventKind::TurnFinished { .. }
                    | norte_code_wire::ServerEventKind::TurnStopped { .. }
            )
        );
    let mut parked = model.workspace.take(target).unwrap_or_default();
    let visible = model.registry.replace_focus(Some(target.clone()));
    fold_scoped_event(event, parked.transcript_tree(), model, commands);
    let changed =
        previous_turn != model.session().turn || previous_attachment != model.session().attachment;
    if let Some(message) = compaction_dock_message
        && let Some(dock) = tree.find_mut::<ui::CommandDock>("command_dock")
    {
        dock.finish_progress_for_session(target.as_str(), message);
    }
    model.registry.replace_focus(visible);
    model.workspace.put(target, parked);
    if finished && !detached_job_turn {
        let title = model
            .registry
            .state(target)
            .and_then(|state| state.title.as_deref())
            .unwrap_or(target.as_str());
        toast(
            tree,
            &format!("{title} finished its turn"),
            ui::Tone::Neutral,
        );
    }
    changed || finished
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

    // Opening a session mounts it: its state is created on first sight, and
    // the conversation being left is parked so it comes back intact.
    //
    // The exception is a session created by the first message of a draft: what
    // is on screen is already that session's own optimistic message, so it
    // stays where it is instead of being parked under the draft's placeholder.
    let key = norte_code_wire::SessionKey::new(session.session_id.clone());
    let already_open = model.registry.state(&key).is_some();
    let leaving = model.registry.focused().cloned();
    model.focus_session(&key);
    // The screen already holds this session's own optimistic message when the
    // host is confirming a draft's first send; only a real switch swaps.
    let same_screen = leaving.as_ref() == Some(&key) || preserve_transcript;
    if !same_screen {
        crate::app::swap_session_workspace(tree, model, leaving.as_ref());
    }
    if !already_open {
        let state = model.session_mut();
        state.attachment = SessionAttachmentState::Connecting;
        state.model.clone_from(&session.model);
        state.provider.clone_from(&session.provider);
        state.reasoning.clone_from(&session.reasoning);
        state.is_subagent = session.parent_session_id.is_some();
        state.title = Some(title);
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
            // The overview is already grouped per session; the rollup reads
            // those buckets instead of walking request rows again.
            model.telemetry_usage = crate::session_stats::shared_by_buckets(&report.sessions);
            model.telemetry = Some(Arc::clone(report));
        }
        ClientEvent::CostGlobal(cost) => {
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
        model.session_mut().session_phase = None;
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
    const EVENTS_PER_FRAME: usize = 128;
    let Some(receiver) = events else {
        return DrainOutcome::default();
    };
    let mut changed = false;
    let mut count = 0usize;
    while count < EVENTS_PER_FRAME {
        let next_event = receiver.try_recv();
        if next_event.is_ok() {
            count += 1;
        }
        match next_event {
            Ok(ClientEvent::Session { target, event }) => {
                if model.session().key.as_ref() == Some(&target) {
                    changed |= fold_scoped_event(*event, tree, model, commands);
                } else {
                    changed |= fold_parked_event(model, tree, &target, *event, commands);
                }
            }
            Ok(ClientEvent::OlderHistory(items)) => {
                changed = fold_older_history(tree, items) || changed;
            }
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
            Ok(ClientEvent::Reconnecting | ClientEvent::Reconnected) => {}
            Ok(ClientEvent::ModelSelection {
                session,
                provider,
                model: model_id,
            }) => {
                if model.registry.state(&session).is_none() {
                    continue;
                }
                let state = model.registry.state_mut(&session);
                state.model = Some(norte_code_wire::AgentRef {
                    id: model_id,
                    version: String::new(),
                });
                state.provider = Some(provider);
                state.pending_model = None;
                // The held window belonged to the previous model.
                state.context.window = None;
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
                model.session_mut().subagents.clear();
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
            Ok(ClientEvent::DataCleared) => {
                if let Some(overlay) = tree.find_mut::<ui::ClearDataOverlay>("clear_data_overlay") {
                    overlay.close();
                }
                if let Some(dock) = tree.find_mut::<ui::CommandDock>("command_dock") {
                    dock.show("Session data cleared", false);
                }
                model.sessions.clear();
                model.registry.clear();
                model.workspace = SessionWorkspace::default();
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
                model.session_mut().subagents.clear();
                model.telemetry = None;
                model.telemetry_usage = crate::session_stats::SharedUsage::default();
                model.cost = None;
                model.quota = None;
                model.session_mut().plugin_rail = None;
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
            Ok(ClientEvent::McpLoaded(catalog)) => {
                if let Some(overlay) = tree.find_mut::<ui::McpOverlay>("mcp_overlay") {
                    overlay.loaded(catalog);
                }
                changed = true;
            }
            Ok(ClientEvent::McpFailed(reason)) => {
                if let Some(overlay) = tree.find_mut::<ui::McpOverlay>("mcp_overlay") {
                    overlay.fail(reason.to_string());
                }
                changed = true;
            }
            Ok(
                event @ (ClientEvent::Models(_)
                | ClientEvent::Plans(_)
                | ClientEvent::Jobs(_)
                | ClientEvent::Children(_)
                | ClientEvent::Telemetry(_)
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
                    && let Some(session) = model.session().key.as_ref()
                    && let Some(dock) = tree.find_mut::<ui::CommandDock>("command_dock")
                {
                    dock.finish_progress_for_session(session.as_str(), "Compaction failed");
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
    DrainOutcome {
        changed,
        events: count,
    }
}
