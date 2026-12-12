//! Key presses: shortcuts, prompts, and the composer send path.

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

use crate::client::{ClientEvent, UiCommand, start};
use crate::config::ClientConfig;
use crate::ui;
use crate::ui_model::{SessionAttachmentState, Tab, TurnState, UiModel};

use super::super::event_fold::{notice, toast};
use super::palette::handle_palette_key;
#[path = "turn_controls.rs"]
mod turn_controls;
use super::slash_actions::{
    execute_slash_command, handle_slash_suggestion_key, sync_slash_suggestions,
};
use super::{
    cycle_theme, digit_switches_tab, scroll_page, settle_input, switch_tab, toggle_list_focus,
};
use turn_controls::{cancel_active_turn, detach_active_call};

fn models_page(tree: &terminalui::Tree) -> Option<&ui::ModelsPage> {
    tree.find::<ui::ModelsPage>("models")
}

fn models_page_mut(tree: &mut terminalui::Tree) -> Option<&mut ui::ModelsPage> {
    tree.find_mut::<ui::ModelsPage>("models")
}

fn toggle_delete_choice(tree: &mut terminalui::Tree, model: &UiModel) -> bool {
    if model.tab != Tab::Models || !models_page(tree).is_some_and(ui::ModelsPage::confirming_delete)
    {
        return false;
    }
    if let Some(page) = models_page_mut(tree) {
        page.toggle_dialog_choice();
    }
    true
}

fn warn_about_unremovable_key(tree: &mut terminalui::Tree, model: &UiModel) -> bool {
    if model.tab != Tab::Models
        || models_page(tree).is_some_and(ui::ModelsPage::can_delete_selected_key)
    {
        return false;
    }
    toast(tree, "only saved keys can be removed", ui::Tone::Warn);
    true
}

pub(super) fn overlay_owns_enter(tree: &terminalui::Tree) -> bool {
    let prompt_open = tree
        .find::<ui::KeyPrompt>("key_prompt")
        .is_some_and(ui::KeyPrompt::is_open);
    let plan_open = tree
        .find::<ui::PlanOverlay>("plan_overlay")
        .is_some_and(ui::PlanOverlay::is_open);
    let host_open = tree
        .find::<ui::HostOverlay>("host_overlay")
        .is_some_and(ui::HostOverlay::is_open);
    let plugin_list_open = tree
        .find::<ui::PluginListOverlay>("plugin_list_overlay")
        .is_some_and(ui::PluginListOverlay::is_open);
    let artifacts_open = tree
        .find::<ui::ArtifactsOverlay>("artifacts_overlay")
        .is_some_and(ui::ArtifactsOverlay::is_open);
    let todos_open = tree
        .find::<ui::TodoOverlay>("todo_overlay")
        .is_some_and(ui::TodoOverlay::is_open);
    let mcp_open = tree
        .find::<ui::McpOverlay>("mcp_overlay")
        .is_some_and(ui::McpOverlay::is_open);
    prompt_open
        || plan_open
        || host_open
        || plugin_list_open
        || artifacts_open
        || todos_open
        || mcp_open
}

fn keep_chat_focus(
    tree: &mut terminalui::Tree,
    model: &UiModel,
    key: crossterm::event::KeyEvent,
) -> bool {
    if model.tab == Tab::Chat
        && !overlay_owns_enter(tree)
        && matches!(
            (key.modifiers, key.code),
            (KeyModifiers::NONE, KeyCode::Tab) | (KeyModifiers::SHIFT, KeyCode::BackTab)
        )
    {
        if model.session().observer() {
            tree.focus("take_control");
        } else {
            tree.focus("composer");
        }
        true
    } else {
        false
    }
}

fn reconnect(
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    events: &mut Option<tokio::sync::mpsc::Receiver<ClientEvent>>,
    model: &mut UiModel,
    config: Option<&ClientConfig>,
) {
    if matches!(
        model.session().attachment,
        SessionAttachmentState::Failed { .. } | SessionAttachmentState::Connecting
    ) && let Some(session) = model.session().key.clone()
        && let Some(commands) = commands.as_ref()
        && !commands.is_closed()
    {
        let _ = commands.try_send(UiCommand::RetrySessionStream(session));
    } else if let SessionAttachmentState::Failed { .. } = model.session().attachment {
        if let Some(cfg) = config {
            model.registry.transport_lost();
            let (commands_tx, events_rx) = start(cfg.clone());
            *commands = Some(commands_tx);
            *events = Some(events_rx);
            model.session_mut().attachment = SessionAttachmentState::Connecting;
        }
    } else if let Some(commands) = commands.as_ref() {
        let _ = commands.try_send(UiCommand::Refresh);
        let _ = commands.try_send(UiCommand::RefreshViews);
    }
}

fn pass_to_tree(
    tree: &mut terminalui::Tree,
    key: crossterm::event::KeyEvent,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    events: &mut Option<tokio::sync::mpsc::Receiver<ClientEvent>>,
    model: &mut UiModel,
    config: Option<&ClientConfig>,
) -> bool {
    if overlay_owns_enter(tree) && matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
        // Modal prompts own focus; never let Tab escape to the chat composer.
        return false;
    }
    match (key.modifiers, key.code) {
        (KeyModifiers::ALT, KeyCode::Char('c')) if model.session().observer() => {
            crate::app::drain::request_control(tree, commands.as_ref(), model);
            return false;
        }
        (KeyModifiers::NONE, KeyCode::Tab) | (KeyModifiers::SHIFT, KeyCode::BackTab)
            if keep_chat_focus(tree, model, key) =>
        {
            return false;
        }
        (KeyModifiers::CONTROL, KeyCode::Char('g')) if model.session().turn.is_active() => {
            detach_active_call(tree, commands, model);
            return false;
        }
        (KeyModifiers::CONTROL, KeyCode::Char('c')) => {
            let copied = tree
                .find_mut::<ui::Composer>("composer")
                .is_some_and(ui::Composer::copy_selection);
            if copied {
                return false;
            }
            // An empty selection cancels only an active turn. Ctrl-Q quits.
            if !model.session().turn.is_active() {
                return false;
            }
            let _ = cancel_active_turn(tree, commands, model);
            return false;
        }
        (KeyModifiers::NONE, KeyCode::Tab) if model.tab.is_list_tab() => {
            toggle_list_focus(tree, model.tab);
            return false;
        }
        (KeyModifiers::ALT, KeyCode::Char(']')) => {
            super::navigation::cycle_session(tree, model, true);
            return false;
        }
        (KeyModifiers::ALT, KeyCode::Char('[')) => {
            super::navigation::cycle_session(tree, model, false);
            return false;
        }
        (KeyModifiers::CONTROL, KeyCode::Tab) => {
            switch_tab(tree, model, model.tab.next());
            return false;
        }
        (KeyModifiers::CONTROL | KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::BackTab) => {
            switch_tab(tree, model, model.tab.previous());
            return false;
        }
        (KeyModifiers::CONTROL, KeyCode::End)
            if model.tab == Tab::Chat && !overlay_owns_enter(tree) =>
        {
            if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                stream.jump_live();
            }
            return false;
        }
        (KeyModifiers::NONE, KeyCode::PageUp) if !overlay_owns_enter(tree) => {
            scroll_page(tree, model.tab, -6);
            return false;
        }
        (KeyModifiers::NONE, KeyCode::PageDown) if !overlay_owns_enter(tree) => {
            scroll_page(tree, model.tab, 6);
            return false;
        }
        (KeyModifiers::CONTROL, KeyCode::Char('r')) => {
            reconnect(commands, events, model, config);
            return false;
        }
        (KeyModifiers::CONTROL, KeyCode::Char('t')) => {
            cycle_theme(tree, model);
            return false;
        }
        (KeyModifiers::NONE | KeyModifiers::CONTROL, KeyCode::Enter) => {
            // Plain Enter sends from Chat; Shift+Enter is left to the tree
            // and lands as a newline in the composer.
            if !overlay_owns_enter(tree) && model.tab == Tab::Chat {
                if tree.focused_id() == Some("take_control") {
                    crate::app::drain::request_control(tree, commands.as_ref(), model);
                    return false;
                }
                send_current_prompt(tree, commands, model);
                return false;
            }
            // Other tabs let Enter fall through to the page's own handler.
        }
        (KeyModifiers::CONTROL | KeyModifiers::ALT, KeyCode::Char(digit)) => {
            if let Some(tab) = Tab::from_digit(digit) {
                switch_tab(tree, model, tab);
                return false;
            }
        }
        (KeyModifiers::NONE, KeyCode::Char(digit)) if digit_switches_tab(tree, model) => {
            if let Some(tab) = Tab::from_digit(digit) {
                switch_tab(tree, model, tab);
                return false;
            }
        }
        _ => {}
    }
    true
}

/// Handle one key press; returns `true` when the loop quits.
pub(in crate::app) fn handle_key(
    tree: &mut terminalui::Tree,
    key: crossterm::event::KeyEvent,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    events: &mut Option<tokio::sync::mpsc::Receiver<ClientEvent>>,
    model: &mut UiModel,
    config: Option<&ClientConfig>,
) -> bool {
    // Enhanced terminals report release separately. Never dispatch it as a
    // shortcut, navigation step, or text input.
    if key.kind == KeyEventKind::Release {
        return false;
    }
    if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('q') {
        return true;
    }
    if super::handle_clear_key(tree, commands.as_ref(), key) {
        return false;
    }
    if super::plan_overlay_visible(tree) {
        let _ = tree.handle_event(&terminalui::InputEvent::Key(key));
        ui::sync_views(tree, model);
        return false;
    }
    if handle_palette_key(tree, key, commands, model) {
        return false;
    }
    // The host may have transferred control before this client folds the grant.
    // Keep printable input locally, never replay Enter or dispatch draft commands.
    if model.tab == Tab::Chat
        && model.session().observer()
        && model.session().takeover_pending
        && !overlay_owns_enter(tree)
    {
        match (key.modifiers, key.code) {
            (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char(ch)) if !ch.is_control() => {
                if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
                    composer.insert_draft_char(ch);
                }
                return false;
            }
            (_, KeyCode::Enter) => return false,
            _ => {}
        }
    }
    if !overlay_owns_enter(tree) && handle_slash_suggestion_key(tree, key, model) {
        settle_input(tree, commands, model);
        return false;
    }
    if key.modifiers == KeyModifiers::CONTROL
        && matches!(key.code, KeyCode::Char('d') | KeyCode::Delete)
        && warn_about_unremovable_key(tree, model)
    {
        return false;
    }
    if key.modifiers == KeyModifiers::NONE
        && key.code == KeyCode::Tab
        && toggle_delete_choice(tree, model)
    {
        return false;
    }
    if !pass_to_tree(tree, key, commands, events, model, config) {
        settle_input(tree, commands, model);
        sync_slash_suggestions(tree, model);
        return false;
    }
    let cancel_on_escape = key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE;
    let input = terminalui::InputEvent::from(Event::Key(key));
    let outcome = tree.handle_event(&input);
    if let Some(page) = tree.find_mut::<ui::TelemetryPage>("telemetry")
        && let Some(window) = page.take_requested_window()
        && let Some(commands) = commands.as_ref()
    {
        let _ = commands.try_send(UiCommand::RefreshTelemetry(window));
    }
    if cancel_on_escape && outcome.is_ignored() && model.session().turn.is_active() {
        let _ = cancel_active_turn(tree, commands, model);
    }
    settle_input(tree, commands, model);
    sync_slash_suggestions(tree, model);
    false
}

pub(in crate::app) fn drain_key_prompt(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
) {
    let Some(action) = tree
        .find_mut::<ui::KeyPrompt>("key_prompt")
        .and_then(ui::KeyPrompt::take_action)
    else {
        return;
    };
    match action {
        ui::KeyPromptAction::Submit { provider, key } => {
            if let Some(commands) = commands {
                let _ = commands.try_send(UiCommand::SaveSecret { provider, key });
            }
        }
        ui::KeyPromptAction::Cancel => {}
    }
}

pub(in crate::app) fn apply_key_intent(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
    intent: ui::KeyIntent,
) {
    match intent {
        ui::KeyIntent::SwitchModel {
            provider,
            model: model_id,
        } => {
            set_model(tree, commands, model, &provider, &model_id);
        }
        ui::KeyIntent::Expand { provider } => {
            if let Some(page) = tree.find_mut::<ui::ModelsPage>("models") {
                page.expand(&provider);
            }
        }
    }
}

fn key_intent_for(provider: String, model_id: Option<String>) -> crate::ui::KeyIntent {
    match model_id {
        Some(model) => crate::ui::KeyIntent::SwitchModel { provider, model },
        None => crate::ui::KeyIntent::Expand { provider },
    }
}

/// Select a model for the active session or the next sessionless draft.
pub(in crate::app) fn set_model(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
    provider: &str,
    model_id: &str,
) {
    if let Some(session) = model.session().key.clone() {
        // Update the visible selection immediately; the host's session-list
        // refresh can arrive later (or fail independently).
        model.session_mut().model = Some(norte_code_wire::AgentRef {
            id: model_id.to_owned(),
            version: String::new(),
        });
        model.session_mut().provider = Some(provider.to_owned());
        model.session_mut().pending_model = None;
        if let Some(commands) = commands.as_ref() {
            let _ = commands.try_send(UiCommand::SetModel {
                session,
                provider: provider.to_owned(),
                model: model_id.to_owned(),
            });
        }
    } else {
        model.session_mut().pending_model = Some(crate::client::NewSessionModel {
            provider: provider.to_owned(),
            model: model_id.to_owned(),
        });
    }
    ui::update_models(tree, model);
}

/// Ask for the provider's key, remembering what to do once saved.
pub(in crate::app) fn open_key_prompt(
    tree: &mut terminalui::Tree,
    provider: &str,
    model_id: Option<String>,
    env_keys: &[String],
) {
    if let Some(prompt) = tree.find_mut::<ui::KeyPrompt>("key_prompt") {
        prompt.open_with_intent(
            provider.to_owned(),
            env_keys,
            key_intent_for(provider.to_owned(), model_id),
        );
    }
}

fn may_submit(tree: &mut terminalui::Tree, model: &UiModel) -> bool {
    if !matches!(
        model.session().attachment,
        SessionAttachmentState::Attached | SessionAttachmentState::Ready
    ) {
        notice(
            tree,
            "raep not attached; message not sent (Ctrl+R retries)".into(),
            ui::Tone::Warn,
        );
        return false;
    }
    if !model.session().can_write() {
        notice(
            tree,
            format!("message not sent · {}", model.session().status()),
            ui::Tone::Warn,
        );
        return false;
    }
    if model.session().key.is_some() && !model.active_session_has_model() {
        notice(
            tree,
            "no model selected; message not sent (3 Models, Enter to choose)".into(),
            ui::Tone::Warn,
        );
        return false;
    }
    true
}

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn send_current_prompt(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    let (raw_prompt, parts, attachments) = tree
        .find::<ui::Composer>("composer")
        .map(|composer| {
            (
                composer.expanded_text(),
                composer.wire_parts(),
                composer.pending_attachments(),
            )
        })
        .unwrap_or_default();
    if raw_prompt.starts_with('/')
        && !raw_prompt.starts_with("//")
        && !super::slash_command::is_path_input(&raw_prompt)
    {
        execute_slash_command(tree, commands.as_ref(), model, &raw_prompt, &parts);
        sync_slash_suggestions(tree, model);
        return;
    }
    let prompt = raw_prompt.trim().to_owned();
    if prompt.is_empty() && parts.is_empty() && attachments.is_empty() {
        return;
    }
    if !may_submit(tree, model) {
        return;
    }
    let display_prompt = if prompt.is_empty() {
        format!("sent {} attachment(s)", attachments.len().max(parts.len()))
    } else {
        prompt.clone()
    };
    let Some(commands) = commands.as_ref() else {
        notice(
            tree,
            "the client is not ready; draft kept".into(),
            ui::Tone::Warn,
        );
        return;
    };
    let prompt_history = prompt.clone();
    let queue_mode = model.preferences.send_mode.label();
    let ticket = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Err(error) = commands.try_send(UiCommand::Send {
        ticket,
        session: model.session().key.clone(),
        text: prompt,
        parts,
        attachments,
        queue_mode: queue_mode.to_string(),
        new_session_model: model.session().pending_model.clone(),
        new_session_reasoning: model.session().pending_reasoning.clone(),
    }) {
        let reason = match error {
            tokio::sync::mpsc::error::TrySendError::Full(_) => "the client is busy; draft kept",
            tokio::sync::mpsc::error::TrySendError::Closed(_) => "the client stopped; draft kept",
        };
        notice(tree, reason.into(), ui::Tone::Warn);
        return;
    }
    if model.session().active_turn.is_none() {
        model.session_mut().session_phase = None;
        model.session_mut().turn = TurnState::Connecting;
    }
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.push(ui::Item::User {
            request: Some(ticket),
            text: display_prompt,
            turn: None, // A running turn belongs to the previous prompt, never to this optimistic row.
        });
        stream.start_thinking();
    }
    if !prompt_history.is_empty()
        && let Some(composer) = tree.find_mut::<ui::Composer>("composer")
    {
        composer.push_history(&prompt_history);
    }
    if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
        composer.clear();
    }
}
