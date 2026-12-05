//! Runtime state: plugins, plans, jobs, stats, and compaction events.

use norte_code_wire::ServerEventKind;

use crate::ui_model::UiModel;

use super::jobs::{
    fold_compaction_finished, fold_compaction_started, fold_job_finished, fold_job_started,
    fold_request_usage, fold_session_stats, job_summary,
};

pub(in crate::app) fn fold_runtime_event(
    kind: &ServerEventKind,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) {
    if let ServerEventKind::PluginProgress(progress) = kind {
        model.plugin_job = Some(crate::ui_model::PluginJob {
            operation: progress.operation.clone(),
            step: progress.step,
            total: progress.total,
            stage: progress.stage.clone(),
        });
        return;
    }
    if let ServerEventKind::PluginChanged { .. } = kind {
        model.plugin_job = None;
        return;
    }
    if let ServerEventKind::PlanList(listed) = kind {
        model.session_mut().plans.clone_from(&listed.plans);
        return;
    }
    if let ServerEventKind::JobList(listed) = kind {
        model.session_mut().jobs = listed.jobs.iter().map(job_summary).collect();
        return;
    }
    if let ServerEventKind::JobStarted(started) = kind {
        fold_job_started(&started.job_id, &started.command, tree, model);
        return;
    }
    if let ServerEventKind::JobFinished(finished) = kind {
        fold_job_finished(&finished.job, tree, model);
        return;
    }
    if let ServerEventKind::SessionStats(stats) = kind {
        fold_session_stats(stats.context_used, stats.context_window, model);
        return;
    }
    if let ServerEventKind::RequestReconstructed(request) = kind {
        fold_request_usage(&request.usage, model);
        return;
    }
    if let ServerEventKind::CompactionStarted(started) = kind {
        fold_compaction_started(started.reason, tree);
        return;
    }
    if let ServerEventKind::CompactionFinished(finished) = kind {
        fold_compaction_finished(
            finished.compacted,
            finished.summary.as_deref(),
            finished.error.as_deref(),
            tree,
        );
    }
}
