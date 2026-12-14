//! Send the active composer draft, preserving the draft if dispatch fails.
use super::super::slash_actions::{execute_slash_command, sync_slash_suggestions};
use crate::{
    app::event_fold::notice,
    client::UiCommand,
    ui,
    ui_model::{SessionAttachmentState, TurnState, UiModel},
};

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
pub(super) fn send_current_prompt(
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
    #[cfg(all(test, unix))]
    if model.session().has_projection() {
        model.session_mut().offer_text(tree, &raw_prompt);
        return;
    }
    if raw_prompt.starts_with('/')
        && !raw_prompt.starts_with("//")
        && !super::super::slash_command::is_path_input(&raw_prompt)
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
