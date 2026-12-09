//! The payloads this host serializes, one struct per frame.

use norte_code_wire::SessionKey;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DelegatorControlRequest {
    pub(crate) action: DelegatorControlAction,
    pub(crate) child_session_id: SessionKey,
}

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DelegatorControlAction {
    Suspend,
    Release,
}

/// A `SESSION_CLOSE` request.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CloseSessionRequest {
    /// Whether the stored session is purged as well.
    #[serde(default)]
    pub(crate) purge: bool,
}

/// An `ACK` request: the last sequence the client has seen.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AckRequest {
    pub(crate) last_seq: u64,
}

/// A `CANCEL_JOB` request.
///
/// The job may be named by the envelope instead, so both fields are optional
/// and the envelope wins when it carries an id.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CancelJobRequest {
    #[serde(default)]
    pub(crate) job_id: Option<String>,
    /// How long the job may take to stop, in milliseconds.
    #[serde(default)]
    pub(crate) grace_ms: Option<u64>,
}

/// A `JOB_GET` request: the job and where its output starts.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JobGetRequest {
    #[serde(default)]
    pub(crate) job_id: Option<String>,
    #[serde(default)]
    pub(crate) from_index: Option<u64>,
}

/// The session-state payload.
#[derive(Debug, serde::Serialize)]
pub(crate) struct SessionStatePayload<'a> {
    pub(crate) status: SessionStateStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<&'a str>,
    pub(crate) history_summary: Vec<norte_code_wire::HistoryItemPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) imported_from: Option<&'a norte_code_wire::ImportedFrom>,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum SessionStateStatus {
    Active,
}

pub(crate) struct HistoryItemView {
    pub(crate) turn: Option<u64>,
    pub(crate) role: norte_code_wire::MessageRole,
    pub(crate) kind: norte_code_wire::ReplayedKind,
    pub(crate) text: String,
    pub(crate) timestamp: i64,
    pub(crate) rewound: bool,
    pub(crate) origin: Option<Value>,
    pub(crate) max_content_bytes: Option<usize>,
    pub(crate) call_id: Option<String>,
}

pub(crate) fn history_item_value(item: HistoryItemView) -> norte_code_wire::HistoryItemPayload {
    let kind = match item.kind {
        norte_code_wire::ReplayedKind::Text => item.role.history_item(),
        norte_code_wire::ReplayedKind::Reasoning => norte_code_wire::HistoryItemKind::Reasoning,
        norte_code_wire::ReplayedKind::ToolCall => norte_code_wire::HistoryItemKind::ToolCall,
        norte_code_wire::ReplayedKind::ToolResult => norte_code_wire::HistoryItemKind::ToolResult,
        norte_code_wire::ReplayedKind::Refusal => norte_code_wire::HistoryItemKind::Refusal,
    };
    let (content, truncated) = if let Some(max) = item.max_content_bytes {
        let mut content = item.text;
        let mut end = max.min(content.len());
        while !content.is_char_boundary(end) {
            end = end.saturating_sub(1);
        }
        let truncated = end < content.len();
        content.truncate(end);
        (content, truncated)
    } else {
        (item.text, false)
    };
    norte_code_wire::HistoryItemPayload {
        id: None,
        turn_id: item.turn.map(|turn| format!("turn_{turn}")),
        role: Some(item.role),
        kind: Some(kind),
        content: norte_code_wire::HistoryContentPayload::Text(content),
        timestamp: item.timestamp,
        origin: item.origin,
        rewound: item.rewound,
        truncated: truncated.then_some(true),
        call_id: item.call_id,
    }
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct JobStatePayload<'a> {
    pub(crate) job_id: &'a str,
    pub(crate) status: norte_code_wire::JobState,
    pub(crate) output: &'a str,
    pub(crate) next_index: u64,
}

#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub(crate) struct JobListEntry {
    pub(crate) status: norte_code_wire::JobState,
    #[serde(flatten)]
    pub(crate) fields: BTreeMap<String, Value>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct JobListResultPayload {
    pub(crate) jobs: Vec<JobListEntry>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct ContextUpdatedPayload {
    pub(crate) pinned_turn_ids: Vec<String>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct ExportReadyPayload<'a> {
    pub(crate) export_id: &'a str,
    pub(crate) download_url: String,
    pub(crate) bytes: usize,
    pub(crate) sha256: &'a str,
    pub(crate) expires_at: i64,
    pub(crate) sessions: u32,
    pub(crate) encrypted: bool,
    pub(crate) signed: bool,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct ImportAgentAvailability<'a> {
    pub(crate) agent_id: &'a str,
    pub(crate) version: &'a str,
    pub(crate) available: bool,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ImportSignatureStatus {
    Absent,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct ImportPreviewPayload<'a> {
    pub(crate) import_id: &'a str,
    pub(crate) bundle_version: &'a str,
    pub(crate) sessions: usize,
    pub(crate) signature: ImportSignatureStatus,
    pub(crate) agents: Vec<ImportAgentAvailability<'a>>,
    pub(crate) warnings: [&'static str; 2],
    pub(crate) expires_at: i64,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct ImportCommittedPayload<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) id_map: BTreeMap<String, String>,
    pub(crate) warnings: [&'static str; 2],
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct HistoryExportItem<'a> {
    pub(crate) role: norte_code_wire::TextRole,
    pub(crate) content: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) turn_id: Option<String>,
    pub(crate) timestamp: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) origin: Option<Value>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct BundleAgent<'a> {
    pub(crate) id: &'a str,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct PortableSessionFile<'a> {
    pub(crate) agent: BundleAgent<'a>,
    pub(crate) title: &'a Option<String>,
    pub(crate) options: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SessionClosedReason {
    Client,
    Purged,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct SessionClosedPayload {
    pub(crate) reason: SessionClosedReason,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct DelegatorStateChangedPayload<'a> {
    pub(crate) child_session_id: &'a str,
    pub(crate) suspended: bool,
    pub(crate) by: DelegatorActor,
    pub(crate) queued_messages: usize,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DelegatorActor {
    Client,
}
#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OutputPartKind {
    Image,
    Document,
    Audio,
    Video,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct OutputPartStartedPayload<'a> {
    pub(crate) part_id: &'a str,
    pub(crate) index: u32,
    #[serde(rename = "type")]
    pub(crate) kind: OutputPartKind,
    pub(crate) mime_type: &'a str,
    pub(crate) streamed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) alt: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) height: Option<u32>,
    pub(crate) bytes_expected: usize,
}

#[derive(Debug, serde::Serialize)]
pub(crate) enum OutputPartStatus {
    #[serde(rename = "OK")]
    Ok,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum OutputPartSource<'a> {
    Output { output_id: &'a str },
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct OutputPartFinishedPayload<'a> {
    pub(crate) part_id: &'a str,
    pub(crate) index: u32,
    pub(crate) status: OutputPartStatus,
    pub(crate) source: OutputPartSource<'a>,
    pub(crate) bytes: usize,
    pub(crate) sha256: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) transcript: Option<&'a str>,
}
