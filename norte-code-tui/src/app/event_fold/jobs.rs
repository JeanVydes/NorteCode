//! Background jobs, context usage, and compaction notices.

use terminalui::components::button::Button;

use crate::compact_notice;
use crate::context::ContextUsage;
use crate::ui;
use crate::ui_model::UiModel;

use super::{notice, toast};

pub(in crate::app) fn fold_job_started(
    job_id: &str,
    command: &str,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) {
    upsert_job(
        model,
        norte_code_wire::JobInfo {
            id: job_id.to_owned(),
            label: command.to_owned(),
            state: norte_code_wire::JobState::Running,
            exit_code: None,
            timed_out: false,
            elapsed_ms: 0,
            output: String::new(),
            dropped: false,
            output_bytes_total: 0,
            tool_call_id: String::new(),
            started_at: 0,
            limits: None,
        },
    );
    notice(
        tree,
        crate::job_notice::started(job_id, command),
        ui::Tone::Neutral,
    );
}

pub(in crate::app) fn fold_job_finished(
    job: &norte_code_wire::JobInfo,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) {
    upsert_job(model, job_summary(job));
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        let state = match job.state {
            norte_code_wire::JobState::Running => None,
            norte_code_wire::JobState::Completed
                if job.exit_code.is_some_and(|code| code != 0) || job.timed_out =>
            {
                Some(ui::ToolState::Failed)
            }
            norte_code_wire::JobState::Completed => Some(ui::ToolState::Done),
            norte_code_wire::JobState::Failed
            | norte_code_wire::JobState::Killed
            | norte_code_wire::JobState::TimedOut => Some(ui::ToolState::Failed),
        };
        if let Some(state) = state {
            stream.set_job_tool_state(&job.tool_call_id, state);
        }
    }
    let text = crate::job_notice::finished(job);
    let tone = crate::job_notice::tone(job);
    toast(tree, &text, tone);
    notice(tree, text, tone);
}

fn upsert_job(model: &mut UiModel, job: norte_code_wire::JobInfo) {
    model
        .session_mut()
        .jobs
        .retain(|existing| existing.id != job.id);
    model.session_mut().jobs.insert(0, job);
}

/// The one job shape the interface keeps: the wire's own.
pub(in crate::app) fn job_summary(info: &norte_code_wire::JobInfo) -> norte_code_wire::JobInfo {
    info.clone()
}

fn set_compact_loading(tree: &mut terminalui::Tree, loading: bool) {
    if let Some(button) = tree.find_mut::<Button>("compact") {
        button.set_loading(loading);
    }
}

pub(in crate::app) fn fold_session_stats(
    context_used: u64,
    context_window: Option<u64>,
    model: &mut UiModel,
) {
    model.session_mut().context = ContextUsage {
        used: context_used,
        window: context_window,
    };
}

pub(in crate::app) fn fold_request_usage(usage: &norte_code_wire::Usage, model: &mut UiModel) {
    let Some(input_tokens) = usage.input_tokens.filter(|tokens| *tokens > 0) else {
        return;
    };
    let context = &mut model.session_mut().context;
    context.used = input_tokens;
    // The window may belong to a model the session no longer runs on: a
    // stats event fixes it at attach time and a switch does not resend it.
    // Keep it only while it can still hold what the request carried.
    if context.window.is_some_and(|window| window < input_tokens) {
        context.window = None;
    }
}

/// Re-reads the context window from the model the session just switched to.
///
/// `ModelChanged` carries no window, and the one held came from the previous
/// model's stats, so it is dropped rather than kept: [`UiModel::effective_context`]
/// then fills it from the active model's catalogue entry.
pub(in crate::app) fn fold_model_changed(model: &mut UiModel) {
    model.session_mut().context.window = None;
}

pub(in crate::app) fn fold_compaction_started(
    reason: norte_code_wire::CompactionReason,
    tree: &mut terminalui::Tree,
) {
    notice(tree, compact_notice::started(reason), ui::Tone::Neutral);
    set_compact_loading(tree, true);
}

pub(in crate::app) fn fold_compaction_finished(
    compacted: bool,
    summary: Option<&str>,
    error: Option<&str>,
    session: Option<&str>,
    tree: &mut terminalui::Tree,
) {
    let (text, tone) = compact_notice::finished(compacted, summary, error);
    if let (Some(session), Some(dock)) = (session, tree.find_mut::<ui::CommandDock>("command_dock"))
    {
        dock.finish_progress_for_session(
            session,
            if error.is_some() {
                "Compaction failed"
            } else if compacted {
                "Context compacted"
            } else {
                "Nothing to compact"
            },
        );
    }
    toast(tree, &text, tone);
    notice(tree, text, tone);
    set_compact_loading(tree, false);
}

#[cfg(test)]
#[path = "../../../tests/unit/app/event_fold/jobs.rs"]
mod tests;
