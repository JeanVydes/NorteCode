//! Mapping service events and requests onto RAEP frame behavior.

use norte_code_wire::{ClientRequestKind, ServerEventKind, SessionKey};
use raep_types::{FrameType, StandardFrameType};
use serde_json::Value;

pub(crate) fn turn_id_for_event(kind: &ServerEventKind) -> Option<u64> {
    match kind {
        ServerEventKind::TurnStarted(started) => Some(started.turn),
        ServerEventKind::TurnPhase(phase) => Some(phase.turn),
        ServerEventKind::SessionPhaseChanged(phase) => phase.turn,
        ServerEventKind::Delta(delta) => Some(delta.turn),
        ServerEventKind::MediaPartCompleted(completed) => Some(completed.turn),
        ServerEventKind::ToolStarted(started) => Some(started.turn),
        ServerEventKind::ToolOutput(output) => Some(output.turn),
        ServerEventKind::ToolFinished(finished) => Some(finished.turn),
        ServerEventKind::RequestReconstructed(request) => Some(request.turn),
        ServerEventKind::TurnFinished(finished) => Some(finished.turn),
        ServerEventKind::TurnStopped(stopped) => stopped.turn,
        ServerEventKind::RetryScheduled(retry) => Some(retry.turn),
        ServerEventKind::RetryStarted(retry) => Some(retry.turn),
        _ => None,
    }
}

pub(crate) fn job_id_for_event(kind: &ServerEventKind) -> Option<String> {
    match kind {
        ServerEventKind::JobStarted(started) => Some(started.id.clone()),
        ServerEventKind::JobProgressDelta(progress) => Some(progress.job_id.clone()),
        ServerEventKind::JobFinished(finished) => Some(finished.job.id.clone()),
        _ => None,
    }
}

pub(crate) fn frame_type_for_event(kind: &ServerEventKind) -> FrameType {
    match kind {
        ServerEventKind::Delta { .. } => standard(StandardFrameType::TokenDelta),
        ServerEventKind::MediaPartCompleted { .. } => {
            standard(StandardFrameType::OutputPartFinished)
        }
        ServerEventKind::ToolStarted { .. } => standard(StandardFrameType::ToolCallStarted),
        ServerEventKind::ToolOutput { .. } => standard(StandardFrameType::ToolOutputDelta),
        ServerEventKind::ToolFinished { .. } => standard(StandardFrameType::ToolCallFinished),
        ServerEventKind::JobStarted { .. } => standard(StandardFrameType::JobStarted),
        ServerEventKind::JobProgressDelta { .. } => standard(StandardFrameType::JobProgressDelta),
        ServerEventKind::JobFinished { .. } => standard(StandardFrameType::JobFinished),
        ServerEventKind::TurnStarted { .. }
        | ServerEventKind::TurnFinished { .. }
        | ServerEventKind::TurnStopped { .. } => standard(StandardFrameType::TurnStateChanged),
        ServerEventKind::JobList { .. } => standard(StandardFrameType::JobListResult),
        ServerEventKind::MessageReplayed { .. } => standard(StandardFrameType::HistoryPage),
        ServerEventKind::HistoryPage(page)
            if page.earlier_history_unavailable && page.items.is_empty() =>
        {
            standard(StandardFrameType::HistoryPage)
        }
        ServerEventKind::Error { .. } => standard(StandardFrameType::Error),
        ServerEventKind::SteerApplied { .. } => standard(StandardFrameType::UserInputAccepted),
        ServerEventKind::ChildSessionStarted { .. } => {
            standard(StandardFrameType::ChildSessionStarted)
        }
        ServerEventKind::ChildSessionUpdated { .. } => {
            standard(StandardFrameType::ChildSessionUpdated)
        }
        ServerEventKind::DelegatorStateChanged { .. } => {
            standard(StandardFrameType::DelegatorStateChanged)
        }
        other => FrameType::Extension(extension_name_for_event(other)),
    }
}

/// Names a `NorteCode` event that has no faithful standard frame.
///
/// Extensions carry the adapter's own payload, so a standard frame is never
/// sent with a shape the standard does not define.
pub(crate) fn extension_name_for_event(kind: &ServerEventKind) -> String {
    let tag = serde_json::to_value(kind)
        .ok()
        .and_then(|value| {
            value
                .get("event")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "event".to_owned());
    format!("norte_code.{tag}")
}

pub(crate) fn session_for_request(kind: &ClientRequestKind) -> Option<&SessionKey> {
    match kind {
        ClientRequestKind::RenameSession { session, .. }
        | ClientRequestKind::DeleteSession { session }
        | ClientRequestKind::CancelTurn { session }
        | ClientRequestKind::StopJobs { session, .. }
        | ClientRequestKind::DetachTurn { session }
        | ClientRequestKind::ListJobs { session }
        | ClientRequestKind::ListPlans { session }
        | ClientRequestKind::Resume { session, .. }
        | ClientRequestKind::SetModel { session, .. }
        | ClientRequestKind::SetReasoning { session, .. }
        | ClientRequestKind::Compact { session }
        | ClientRequestKind::ForkSession { session, .. }
        | ClientRequestKind::ListTools {
            session: Some(session),
        }
        | ClientRequestKind::SessionCompact { session, .. }
        | ClientRequestKind::ContextPin { session, .. }
        | ClientRequestKind::SessionRewind { session, .. }
        | ClientRequestKind::HistoryGet { session, .. }
        | ClientRequestKind::SessionExport { session, .. }
        | ClientRequestKind::RunCommand { session, .. }
        | ClientRequestKind::ActivatePluginAction { session, .. } => Some(session),
        ClientRequestKind::SendMessage { session, .. }
        | ClientRequestKind::CostReport { session } => session.as_ref(),
        ClientRequestKind::CreateSession { .. }
        | ClientRequestKind::ListSessions
        | ClientRequestKind::ListModels
        | ClientRequestKind::ListCatalog
        | ClientRequestKind::ListTools { session: None }
        | ClientRequestKind::RefreshCatalog
        | ClientRequestKind::CatalogUpsertProvider { .. }
        | ClientRequestKind::CatalogRemoveProvider { .. }
        | ClientRequestKind::CatalogUpsertModel { .. }
        | ClientRequestKind::CatalogRemoveModel { .. }
        | ClientRequestKind::ListSkills
        | ClientRequestKind::RefreshSkills
        | ClientRequestKind::ListPlugins
        | ClientRequestKind::InstallPlugin { .. }
        | ClientRequestKind::UpdatePlugins { .. }
        | ClientRequestKind::RemovePlugin { .. }
        | ClientRequestKind::SetPluginEnabled { .. }
        | ClientRequestKind::ListMcp
        | ClientRequestKind::RefreshMcp
        | ClientRequestKind::ListTelemetry { .. }
        | ClientRequestKind::ListTelemetryOverview { .. }
        | ClientRequestKind::ConfigureAgent { .. }
        | ClientRequestKind::SessionImport { .. }
        | ClientRequestKind::SaveSecret { .. }
        | ClientRequestKind::DeleteSecret { .. } => None,
    }
}

/// Whether a command only reads state and can run without an attachment.
pub(crate) fn is_read_only_request(kind: &ClientRequestKind) -> bool {
    matches!(
        kind,
        ClientRequestKind::ListTelemetry { .. }
            | ClientRequestKind::ListTelemetryOverview { .. }
            | ClientRequestKind::CostReport { .. }
            | ClientRequestKind::ListJobs { .. }
            | ClientRequestKind::ListModels
            | ClientRequestKind::ListCatalog
            | ClientRequestKind::ListSkills
            | ClientRequestKind::ListMcp
            | ClientRequestKind::ListTools { .. }
            | ClientRequestKind::ListPlans { .. }
            | ClientRequestKind::ListSessions
    )
}

/// Raw commands with host-wide effects, unfiltered cross-session reads, or no
/// owner binding. Ordinary clients use the principal-aware resource routes.
pub(super) fn requires_admin(kind: &ClientRequestKind) -> bool {
    use ClientRequestKind as K;
    matches!(
        kind,
        K::CreateSession { .. }
            | K::ForkSession { .. }
            | K::ListSessions
            | K::SendMessage { session: None, .. }
            | K::SessionImport { .. }
            | K::RefreshCatalog
            | K::CatalogUpsertProvider { .. }
            | K::CatalogRemoveProvider { .. }
            | K::CatalogUpsertModel { .. }
            | K::CatalogRemoveModel { .. }
            | K::RefreshSkills
            | K::RefreshMcp
            | K::ConfigureAgent { .. }
            | K::InstallPlugin { .. }
            | K::UpdatePlugins { .. }
            | K::RemovePlugin { .. }
            | K::SetPluginEnabled { .. }
            | K::RunCommand { .. }
            | K::ActivatePluginAction { .. }
            | K::SaveSecret { .. }
            | K::DeleteSecret { .. }
            | K::CostReport { session: None }
            | K::ListTelemetry { .. }
            | K::ListTelemetryOverview { .. }
    )
}

pub(crate) fn is_plugin_request(kind: &ClientRequestKind) -> bool {
    matches!(
        kind,
        ClientRequestKind::ListPlugins
            | ClientRequestKind::RunCommand { .. }
            | ClientRequestKind::ActivatePluginAction { .. }
            | ClientRequestKind::InstallPlugin { .. }
            | ClientRequestKind::UpdatePlugins { .. }
            | ClientRequestKind::RemovePlugin { .. }
            | ClientRequestKind::SetPluginEnabled { .. }
    )
}

/// The event a plugin step reports on the session's stream.
pub(crate) fn plugin_progress_event(
    operation: norte_code_wire::PluginProgressOperation,
    step: usize,
    total: usize,
    stage: &str,
) -> norte_code_wire::ServerEvent {
    norte_code_wire::ServerEvent::new(
        0,
        None,
        norte_code_wire::ServerEventKind::PluginProgress(norte_code_wire::PluginProgress {
            operation,
            step: u64::try_from(step).unwrap_or(0),
            total: u64::try_from(total).unwrap_or(0),
            stage: stage.to_owned(),
        }),
    )
}

pub(crate) fn standard(kind: StandardFrameType) -> FrameType {
    FrameType::Standard(kind)
}

pub(crate) fn observer_read_only_frame(kind: &FrameType) -> bool {
    matches!(
        kind,
        FrameType::Standard(
            StandardFrameType::Ack
                | StandardFrameType::HistoryGet
                | StandardFrameType::JobList
                | StandardFrameType::JobGet
        )
    )
}
