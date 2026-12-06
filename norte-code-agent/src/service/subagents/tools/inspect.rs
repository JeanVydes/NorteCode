//! Child inspection tools.

use std::sync::Arc;

use async_trait::async_trait;
use norte::{FnExecutor, ToolContext, ToolOutput};
use norte_code_wire::{ChildState, JobStateExt, SessionKey};

use super::super::CHILD_RESULT_LIMIT;

use super::super::{
    InspectArgs, InspectViewKind, MAX_INSPECT_ITEMS, MAX_INSPECT_JOBS, RwLock, Service,
    SharedChildren, answer, child_key, child_not_found, child_state_reason, clip_chars, parent_key,
    phase_of, registered_child_state, service_of,
};
use crate::service::subagent_views::{
    ChildResult, ChildStatus, InspectView, JobView, ReplayEventView,
};
use crate::service::turn_history::{compaction_ancestors, replay_events};

/// `inspect_agent` (RFC 8.2.7): look at a child the parent spawned.
pub(crate) struct InspectAgent {
    children: SharedChildren,
    service: Arc<RwLock<Option<Arc<Service>>>>,
}

impl InspectAgent {
    /// An inspector over the shared child registry.
    pub(crate) fn new(
        children: SharedChildren,
        service: Arc<RwLock<Option<Arc<Service>>>>,
    ) -> Self {
        Self { children, service }
    }

    /// Turns the tool into a declaration the core registry accepts.
    pub(crate) fn into_declaration(self) -> norte::ToolDeclaration<InspectArgs> {
        norte::ToolDeclaration::new(
            "inspect_agent",
            norte_code_prompts::TOOL_INSPECT_AGENT,
            Arc::new(self),
        )
    }
}

#[async_trait]
impl FnExecutor<InspectArgs, ToolOutput> for InspectAgent {
    async fn call(&self, _args: InspectArgs) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::error("inspect_agent needs a session"))
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        args: InspectArgs,
    ) -> norte::Result<ToolOutput> {
        if let Some(error) = validate_inspect_args(&args) {
            return Ok(ToolOutput::error(error));
        }
        let (Some(parent), Some(service)) = (context.session, service_of(&self.service)) else {
            return Ok(ToolOutput::error(
                "inspect_agent needs a client attached: a child belongs to a parent session",
            ));
        };
        let Some(parent_key) = parent_key(&service, parent) else {
            return Ok(ToolOutput::error(
                "inspect_agent: parent session is unknown",
            ));
        };
        let child = match child_key(&args.child_session_id) {
            Ok(child) => child,
            Err(error) => return Ok(ToolOutput::error(format!("INVALID_CHILD_ID: {error}"))),
        };
        if self.children.get(&parent_key, &child).is_none() {
            return Ok(ToolOutput::error(child_not_found(&args.child_session_id)));
        }
        let view = args.view.unwrap_or_default();
        match view {
            InspectViewKind::Status => {
                let Some(registered) = self.children.get(&parent_key, &child) else {
                    return Ok(ToolOutput::error(child_not_found(&args.child_session_id)));
                };
                let phase = phase_of(&service, &child);
                let state = registered_child_state(&registered, phase);
                let reason = child_state_reason(&registered, phase);
                let title = service
                    .lock_sessions()
                    .get(&child)
                    .and_then(|record| record.title.clone())
                    .unwrap_or_default();
                Ok(ToolOutput::text(answer(&InspectView::Status {
                    child_session_id: child.as_str(),
                    status: ChildStatus {
                        state,
                        title,
                        delegator_suspended: registered.suspended,
                        reason,
                        result: registered.last_result.clone().map(|summary| ChildResult {
                            summary_truncated: summary.chars().count() >= CHILD_RESULT_LIMIT,
                            status: match state {
                                ChildState::Failed => "failed",
                                _ => "completed",
                            },
                            summary,
                            output_schema_valid: None,
                            output: None,
                        }),
                    },
                })))
            }
            InspectViewKind::Transcript => Ok(inspect_transcript(&service, &child, &args).await),
            InspectViewKind::Jobs => Ok(inspect_jobs(&service, &child, &args)),
            InspectViewKind::Events => Ok(inspect_events(&service, &child, &args).await),
        }
    }
}

pub(super) fn validate_inspect_args(args: &InspectArgs) -> Option<String> {
    let view = args.view.unwrap_or_default();
    if args.head.is_some() && args.tail.is_some() {
        return Some(
            "CONFLICTING_ARGUMENT: `head` and `tail` both choose which entries to return; set only one. `limit` is the count when neither is set."
                .to_owned(),
        );
    }
    if args.head.is_some() || args.tail.is_some() {
        if args.limit.is_some() {
            return Some(
                "UNUSED_ARGUMENT: `limit` does not combine with `head` or `tail`; the count is the head/tail value. Omit `limit`."
                    .to_owned(),
            );
        }
        if view == InspectViewKind::Status {
            return Some(
                "UNUSED_ARGUMENT: view `status` returns one entry and has no pagination. Omit `head`, `tail` and `limit`."
                    .to_owned(),
            );
        }
    }
    match view {
        InspectViewKind::Status if args.from_seq.is_some() || args.limit.is_some() => Some(
            "UNUSED_ARGUMENT: view `status` has no pagination. Omit `from_seq` and `limit`, or choose `transcript`, `events`, or `jobs`.".to_owned(),
        ),
        InspectViewKind::Jobs if args.from_seq.is_some() => Some(
            "UNUSED_ARGUMENT: view `jobs` does not support `from_seq`; omit it or choose `transcript` or `events`.".to_owned(),
        ),
        _ => {
            if let Some(limit) = args.limit {
                let max = if view == InspectViewKind::Jobs {
                    MAX_INSPECT_JOBS
                } else {
                    MAX_INSPECT_ITEMS
                };
                if !(1..=max).contains(&limit) {
                    return Some(format!(
                        "INVALID_LIMIT: inspect_agent.limit for `{}` must be between 1 and {max}; received {limit}.",
                        inspect_view_name(view)
                    ));
                }
            }
            if let Some(n) = args.head.or(args.tail)
                && !(1..=MAX_INSPECT_ITEMS).contains(&n)
            {
                return Some(format!(
                    "INVALID_LIMIT: inspect_agent.head/tail must be between 1 and {MAX_INSPECT_ITEMS}; received {n}."
                ));
            }
            if view == InspectViewKind::Transcript
                && args.from_seq.is_some_and(|offset| usize::try_from(offset).is_err())
            {
                return Some("INVALID_FROM_SEQ: transcript offset is larger than this server can index; provide a smaller `from_seq` or omit it.".to_owned());
            }
            None
        }
    }
}

fn inspect_view_name(view: InspectViewKind) -> &'static str {
    match view {
        InspectViewKind::Status => "status",
        InspectViewKind::Transcript => "transcript",
        InspectViewKind::Events => "events",
        InspectViewKind::Jobs => "jobs",
    }
}

/// Takes the entries a view should return, in order.
///
/// `head` keeps the first N, `tail` the last N, and `limit` the first N when
/// neither is set. The order is always the view's own (oldest first), so a
/// `tail` answers with the newest entries still in reading order.
fn take_window<T>(items: Vec<T>, args: &InspectArgs, default_limit: usize) -> (Vec<T>, bool) {
    let total = items.len();
    let (kept, truncated): (Vec<T>, bool) = if let Some(n) = args.head {
        (items.into_iter().take(n).collect(), total > n)
    } else if let Some(n) = args.tail {
        let start = total.saturating_sub(n);
        (items.into_iter().skip(start).collect(), start > 0)
    } else {
        let n = args.limit.unwrap_or(default_limit);
        (items.into_iter().take(n).collect(), total > n)
    };
    (kept, truncated)
}

async fn inspect_events(service: &Service, child: &SessionKey, args: &InspectArgs) -> ToolOutput {
    let (nid, spec, _) = match service.require_record(child) {
        Ok(found) => found,
        Err(error) => return ToolOutput::error(format!("CHILD_NOT_FOUND: {error}")),
    };
    let Some(spec) = spec else {
        return ToolOutput::error(format!(
            "inspect_agent: {}",
            service.missing_model_error_for_session(child)
        ));
    };
    let engine = match service.engine(&spec, Some(child)) {
        Ok(engine) => engine,
        Err(error) => return ToolOutput::error(format!("inspect_agent: {error}")),
    };
    let ancestors = compaction_ancestors(service.directory.as_ref(), nid).await;
    let from = args.from_seq.unwrap_or(0);
    let events = replay_events(0, child, &engine, nid, &ancestors).await;
    let events: Vec<ReplayEventView> = events
        .into_iter()
        .filter_map(|event| match event.kind {
            norte_code_wire::ServerEventKind::MessageReplayed(replayed)
                if replayed.index > from =>
            {
                Some(ReplayEventView {
                    index: replayed.index,
                    role: replayed.role,
                    kind: replayed.kind,
                    text: replayed.text,
                })
            }
            _ => None,
        })
        .collect();
    let (events, truncated) = take_window(events, args, 20);
    ToolOutput::text(answer(&InspectView::Events {
        child_session_id: child.as_str(),
        events,
        truncated,
    }))
}

async fn inspect_transcript(
    service: &Service,
    child: &SessionKey,
    args: &InspectArgs,
) -> ToolOutput {
    let (nid, spec, _) = match service.require_record(child) {
        Ok(found) => found,
        Err(error) => return ToolOutput::error(format!("CHILD_NOT_FOUND: {error}")),
    };
    let Some(spec) = spec else {
        return ToolOutput::error(format!(
            "inspect_agent: {}",
            service.missing_model_error_for_session(child)
        ));
    };
    let engine = match service.engine(&spec, Some(child)) {
        Ok(engine) => engine,
        Err(error) => return ToolOutput::error(format!("inspect_agent: {error}")),
    };
    let history = match engine.history(nid).await {
        Ok(history) => history,
        Err(error) => return ToolOutput::error(format!("inspect_agent: {error}")),
    };
    let limit = args.limit.unwrap_or(20);
    let from = usize::try_from(args.from_seq.unwrap_or(0)).unwrap_or(usize::MAX);
    let items: Vec<String> = history
        .iter()
        .skip(from)
        .map(|message| {
            let text = norte::Message::text(message);
            format!("{:?}: {}", message.role, clip_chars(&text, 400))
        })
        .collect();
    let (items, truncated) = take_window(items, args, limit);
    ToolOutput::text(answer(&InspectView::Transcript {
        child_session_id: child.as_str(),
        items,
        truncated,
    }))
}

fn inspect_jobs(service: &Service, child: &SessionKey, args: &InspectArgs) -> ToolOutput {
    let nid = match service.require_record(child) {
        Ok((nid, _, _)) => nid,
        Err(error) => return ToolOutput::error(format!("CHILD_NOT_FOUND: {error}")),
    };
    let jobs = service.jobs.list(Some(nid));
    let jobs: Vec<JobView> = jobs
        .iter()
        .map(|job| JobView {
            job_id: &job.id,
            command: &job.label,
            status: job.state.label(),
        })
        .collect();
    let (jobs, _) = take_window(jobs, args, 20);
    ToolOutput::text(answer(&InspectView::Jobs {
        child_session_id: child.as_str(),
        jobs,
    }))
}
