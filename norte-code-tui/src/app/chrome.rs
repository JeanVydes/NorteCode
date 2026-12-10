//! Chrome synchronization: header and rail state from the model.

use crate::ui;
use crate::ui_model::UiModel;

pub(in crate::app) fn sync_debug_overlay(
    tree: &mut terminalui::Tree,
    snapshot: &crate::metrics::MetricsSnapshot,
    enabled: bool,
) {
    if let Some(overlay) = tree.find_mut::<ui::DebugOverlay>("debug_overlay") {
        overlay.set_enabled(enabled);
        overlay.set_snapshot(snapshot);
    }
}

pub(in crate::app) fn sync_chrome(tree: &mut terminalui::Tree, model: &UiModel) {
    if let Some(host) = tree.find_mut::<ui::HostOverlay>("host_overlay") {
        host.sync(model);
    }
    if let Some(overlay) = tree.find_mut::<ui::PlanOverlay>("plan_overlay") {
        overlay.sync_plans(&model.session().plans);
    }
    if let Some(transcript) = tree.find_mut::<ui::Transcript>("stream") {
        transcript.set_sessionless(model.session().key.is_none());
        transcript.set_turn(model.session().turn);
    }
    let jobs = model
        .session()
        .jobs
        .iter()
        .filter(|job| matches!(job.state, norte_code_wire::JobState::Running))
        .count();
    let theme_name = crate::theme::theme_name(&model.preferences.theme);
    if let Some(header) = tree.find_mut::<ui::Header>("header") {
        if header.turn != model.session().turn {
            header.turn = model.session().turn;
        }
        if header.session_phase != model.session().session_phase {
            header.session_phase = model.session().session_phase;
        }
        if header.theme_name != theme_name {
            theme_name.clone_into(&mut header.theme_name);
        }
        if header.tab != model.tab {
            header.tab = model.tab;
        }
        if header.jobs != jobs {
            header.set_jobs(jobs);
        }
    }
    if let Some(rail) = tree.find_mut::<ui::Rail>("rail") {
        if rail.attachment != model.session().attachment {
            rail.attachment = model.session().attachment.clone();
        }
        let session = model
            .session()
            .key
            .as_ref()
            .map(norte_code_wire::SessionKey::as_str);
        if rail.session.as_deref() != session {
            rail.set_session(session.map(str::to_owned));
        }
        if rail.title != model.session().title {
            rail.set_title(model.session().title.clone());
        }
        if rail.is_subagent != model.session().is_subagent {
            rail.is_subagent = model.session().is_subagent;
        }
        let selection = model.effective_model_selection();
        let model_id = selection.map(|(_, model)| model);
        if rail.model.as_deref() != model_id {
            rail.model = model_id.map(str::to_owned);
        }
        let provider = selection.map(|(provider, _)| provider);
        if rail.provider.as_deref() != provider {
            rail.provider = provider.map(str::to_owned);
        }
        let thinking = model.thinking_mode();
        let queue_mode = model.preferences.send_mode.label();
        if rail.thinking != thinking || rail.queue_mode != queue_mode {
            rail.set_modes(thinking, queue_mode.to_owned());
        }
        let context = model.effective_context();
        if rail.context() != context {
            rail.set_context(context);
        }
        if rail.plans() != model.session().plans.as_slice() {
            rail.set_plans(model.session().plans.clone());
        }
        if rail.todos() != model.session().todos.as_slice() {
            rail.set_todos(model.session().todos.clone());
        }
        if rail.subagents() != model.session().subagents.as_slice() {
            rail.set_subagents(model.session().subagents.clone());
        }
        let views = model
            .session()
            .plugin_rail
            .as_ref()
            .filter(|(selection, _)| model.plugin_widget_scope().as_ref() == Some(selection))
            .map_or(&[][..], |(_, views)| views.as_slice());
        rail.set_plugin_views(views);
    }
}

pub(super) fn contrast_quarters(value: f32) -> u8 {
    const CUTS: &[f32] = &[
        0.375, 0.625, 0.875, 1.125, 1.375, 1.625, 1.875, 2.125, 2.375, 2.625, 2.875, 3.125, 3.375,
        3.625, 3.875,
    ];
    let value = value.clamp(0.25, 4.0);
    let step = CUTS
        .iter()
        .position(|cut| value < *cut)
        .unwrap_or(CUTS.len());
    u8::try_from(step.saturating_add(1)).unwrap_or(4)
}
