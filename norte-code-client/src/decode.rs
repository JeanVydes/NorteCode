#[cfg(feature = "native")]
use norte_code_wire::ClientRequest;
use norte_code_wire::{AgentChange, CanonicalEvent, CatalogKind, ServerEvent, ServiceDataKind};
use raep_types::Envelope;
use serde_json::Value;

#[allow(clippy::wildcard_imports)]
use crate::canonical::*;
use crate::error::ClientError;
#[allow(clippy::wildcard_imports)]
use crate::frame::*;

#[cfg(feature = "native")]
pub(crate) fn timestamp_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(feature = "native")]
pub(crate) fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .flat_map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                vec![byte as char]
            }
            other => format!("%{other:02X}").chars().collect(),
        })
        .collect()
}
/// One frame decoded for a client.
///
/// The event is the protocol-level fact; the rest is the envelope metadata a
/// UI needs to route it (which turn, which job, when, and where in the
/// stream it landed). Every client decodes through this, so no client can
/// drift from the protocol on its own.
#[derive(Clone, Debug)]
pub struct DecodedEvent {
    /// What happened.
    pub event: ServerEvent,
    /// The frame's position in the session stream, when the server sent one.
    pub seq: Option<u64>,
    /// The turn the frame belongs to, as the envelope names it.
    pub turn_id: Option<String>,
    /// The job the frame belongs to, as the envelope names it.
    pub job_id: Option<String>,
    /// The server's timestamp for the frame.
    pub timestamp: i64,
}

/// Decodes a `HISTORY_PAGE` payload into the shared history items.
///
/// The page travels both as a frame payload and as the body of a plain
/// history request, so clients decode both through this.
///
/// # Errors
///
/// Returns [`ClientError`] when the payload is not a history page.
pub fn history_items(payload: &Value) -> Result<Vec<norte_code_wire::HistoryItem>, ClientError> {
    let page: norte_code_wire::HistoryPagePayload = serde_json::from_value(payload.clone())
        .map_err(|error| ClientError::new(format!("invalid history page: {error}")))?;
    Ok(page
        .items
        .into_iter()
        .enumerate()
        .map(|(index, item)| item.into_wire(index))
        .collect())
}

/// Decodes one RAEP frame into the protocol event plus envelope metadata.
///
/// Returns `Ok(None)` for a recognized frame that intentionally produces no
/// client event (for example, a standard control frame this client does not
/// surface) while still allowing callers to account for its sequence.
///
/// # Errors
///
/// Returns [`ClientError`] when the envelope itself is invalid for this client
/// (for example, an unsupported wire version).
pub fn decode_frame(frame: &Envelope<Value>) -> Result<Option<DecodedEvent>, ClientError> {
    let Some(event) = server_event_from_frame(frame)? else {
        return Ok(None);
    };
    Ok(Some(DecodedEvent {
        event,
        seq: frame.seq,
        turn_id: frame.turn_id.as_ref().map(ToString::to_string),
        job_id: frame.job_id.as_ref().map(ToString::to_string),
        timestamp: frame.timestamp,
    }))
}

/// Builds the job summary the wire event carries from the fields a finished
/// job frame reports.
fn job_info(finished: &norte_code_wire::JobFinished) -> norte_code_wire::JobInfo {
    norte_code_wire::JobInfo {
        id: finished.job_id.clone().unwrap_or_default(),
        label: finished.summary.clone(),
        state: finished.status.clone(),
        exit_code: finished.exit_code,
        timed_out: finished.status == norte_code_wire::JobState::TimedOut,
        elapsed_ms: finished.duration_ms,
        output: finished.output_snapshot.clone(),
        dropped: finished.output_truncated,
        output_bytes_total: finished.output_bytes_total,
        tool_call_id: String::new(),
        started_at: 0,
        limits: None,
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) fn standard_event_from_frame(
    frame: &Envelope<Value>,
) -> Result<Option<ServerEvent>, ClientError> {
    let envelope_turn_id = frame.turn_id.as_ref().map(ToString::to_string);
    let frame = FrameView::from_envelope(frame);
    let frame_type = frame.frame_type;
    let turn = frame.turn;
    let job_id = frame.job_id;
    let payload = frame.payload;
    let session = frame.session;
    let event = |kind| ServerEvent {
        request_id: 0,
        session: session.clone(),
        kind,
    };
    let kind = match frame_type {
        None => return Ok(None),
        Some(FrameKind::Other | FrameKind::Error) if payload.is_none() => return Ok(None),
        Some(frame_kind) => {
            let Some(payload) = payload else {
                return Ok(None);
            };
            match frame_kind {
                FrameKind::TokenDelta => {
                    let decoded: norte_code_wire::payload::TokenDelta = from_payload(payload)?;
                    let delta = match decoded.channel {
                        norte_code_wire::payload::TokenChannel::Reasoning => {
                            norte_code_wire::Delta::Reasoning {
                                index: u32::try_from(decoded.index).unwrap_or(u32::MAX),
                                text: decoded.delta,
                            }
                        }
                        // A call's arguments are not answer text: the frame
                        // says so, and a client that draws them as text is
                        // the bug this channel exists to prevent.
                        norte_code_wire::payload::TokenChannel::ToolArguments => {
                            norte_code_wire::Delta::ToolArguments {
                                index: u32::try_from(decoded.index).unwrap_or(u32::MAX),
                                call_id: String::new(),
                                arguments: decoded.delta,
                            }
                        }
                        norte_code_wire::payload::TokenChannel::Text => {
                            norte_code_wire::Delta::Text {
                                index: u32::try_from(decoded.index).unwrap_or(u32::MAX),
                                text: decoded.delta,
                            }
                        }
                    };
                    event(norte_code_wire::ServerEventKind::Delta(
                        norte_code_wire::DeltaEvent { turn, delta },
                    ))
                }
                FrameKind::TurnStateChanged => {
                    // The payload is the spec's own `TurnStateChanged` struct: decode
                    // it whole, so an unknown state or a missing field is an error
                    // from serde, not a silent drop or a hand-rolled lookup.
                    let changed: raep_types::TurnStateChanged = from_payload(payload)?;
                    match changed.state {
                        state
                        @ (raep_types::TurnState::Queued | raep_types::TurnState::Started) => {
                            event(norte_code_wire::ServerEventKind::TurnPhase(
                                norte_code_wire::TurnPhase {
                                    turn,
                                    phase: if state == raep_types::TurnState::Queued {
                                        norte_code_wire::TurnPhaseName::Queued
                                    } else {
                                        norte_code_wire::TurnPhaseName::Started
                                    },
                                },
                            ))
                        }
                        raep_types::TurnState::Completed => {
                            // `phase`/`committed` are NorteCode's own and the
                            // standard frame does not carry them; a client that
                            // needs them asks history. Default to the only
                            // honest pair: idle and committed.
                            event(norte_code_wire::ServerEventKind::TurnFinished(
                                norte_code_wire::TurnFinished {
                                    turn,
                                    phase: norte_code_wire::Phase::Idle,
                                    committed: true,
                                    output_schema_valid: None,
                                },
                            ))
                        }
                        raep_types::TurnState::Cancelled | raep_types::TurnState::Failed => {
                            // A failure carries the text the provider or the
                            // host wrote for the person reading it. Prefer it
                            // over the stop reason: "provider said no" is
                            // actionable, "error" is not.
                            let reason = changed
                                .error
                                .map(|error| error.message)
                                .filter(|message| !message.trim().is_empty())
                                .unwrap_or_else(|| {
                                    match changed.stop_reason {
                                        Some(raep_types::StopReason::EndTurn) => "end_turn",
                                        Some(raep_types::StopReason::MaxTokens) => "max_tokens",
                                        Some(raep_types::StopReason::Error) => "error",
                                        Some(raep_types::StopReason::ToolLimit) => "tool_limit",
                                        Some(raep_types::StopReason::BudgetExceeded) => {
                                            "budget_exceeded"
                                        }
                                        Some(raep_types::StopReason::Cancelled) | None => {
                                            "cancelled"
                                        }
                                    }
                                    .to_owned()
                                });
                            event(norte_code_wire::ServerEventKind::TurnStopped(
                                norte_code_wire::TurnStopped { reason },
                            ))
                        }
                        // Between the boundaries the turn is doing something the
                        // client shows (waiting on the provider, running a tool,
                        // waiting for an approval). It is not an ending.
                        raep_types::TurnState::CallingProvider => {
                            event(norte_code_wire::ServerEventKind::TurnPhase(
                                norte_code_wire::TurnPhase {
                                    turn,
                                    phase: norte_code_wire::TurnPhaseName::CallingProvider,
                                },
                            ))
                        }
                        // The provider's finer phases are detail on top of
                        // `CALLING_PROVIDER`: a client that does not know one
                        // still knows the turn is working.
                        state @ (raep_types::TurnState::Reasoning
                        | raep_types::TurnState::Responding
                        | raep_types::TurnState::PreparingTool
                        | raep_types::TurnState::Compacting
                        | raep_types::TurnState::Retrying) => {
                            event(norte_code_wire::ServerEventKind::TurnPhase(
                                norte_code_wire::TurnPhase {
                                    turn,
                                    phase: match state {
                                        raep_types::TurnState::Reasoning => {
                                            norte_code_wire::TurnPhaseName::Reasoning
                                        }
                                        raep_types::TurnState::Responding => {
                                            norte_code_wire::TurnPhaseName::Responding
                                        }
                                        raep_types::TurnState::PreparingTool => {
                                            norte_code_wire::TurnPhaseName::PreparingTool
                                        }
                                        raep_types::TurnState::Compacting => {
                                            norte_code_wire::TurnPhaseName::Compacting
                                        }
                                        _ => norte_code_wire::TurnPhaseName::Retrying,
                                    },
                                },
                            ))
                        }
                        raep_types::TurnState::ExecutingTool => {
                            event(norte_code_wire::ServerEventKind::TurnPhase(
                                norte_code_wire::TurnPhase {
                                    turn,
                                    phase: norte_code_wire::TurnPhaseName::ExecutingTool,
                                },
                            ))
                        }
                        raep_types::TurnState::AwaitingApproval => {
                            event(norte_code_wire::ServerEventKind::TurnPhase(
                                norte_code_wire::TurnPhase {
                                    turn,
                                    phase: norte_code_wire::TurnPhaseName::AwaitingApproval,
                                },
                            ))
                        }
                    }
                }
                FrameKind::ToolCallStarted => {
                    let decoded: norte_code_wire::payload::ToolStarted = from_payload(payload)?;
                    event(norte_code_wire::ServerEventKind::ToolStarted(
                        norte_code_wire::ToolStartedEvent {
                            turn,
                            call_id: decoded.tool_call_id,
                            tool: decoded.tool_name,
                            arguments: Some(decoded.arguments),
                            source: decoded.source,
                            origin: decoded.origin,
                        },
                    ))
                }
                FrameKind::ToolOutputDelta => {
                    let decoded: norte_code_wire::payload::ToolOutput = from_payload(payload)?;
                    event(norte_code_wire::ServerEventKind::ToolOutput(
                        norte_code_wire::ToolOutputEvent {
                            turn,
                            call_id: decoded.tool_call_id,
                            tool: decoded.tool_name,
                            stream: decoded.stream,
                            text: decoded.delta,
                            last: false,
                        },
                    ))
                }
                FrameKind::ToolCallFinished => {
                    let decoded: norte_code_wire::payload::ToolFinished = from_payload(payload)?;
                    event(norte_code_wire::ServerEventKind::ToolFinished(
                        norte_code_wire::ToolFinishedEvent {
                            turn,
                            call_id: decoded.tool_call_id,
                            // The finish frame carries the name the start announced, so
                            // the ending row can say which call ended. Older servers
                            // omitted it; fall back to empty rather than failing.
                            tool: decoded.tool_name,
                            is_error: decoded.status == norte_code_wire::payload::ToolStatus::Error,
                            error: None,
                            output: decoded.result_summary,
                            truncated: decoded.result_truncated,
                            detached: decoded.status
                                == norte_code_wire::payload::ToolStatus::Cancelled,
                            duration_ms: decoded.duration_ms.unwrap_or_default(),
                        },
                    ))
                }
                FrameKind::UserInputAccepted => {
                    let decoded: norte_code_wire::UserInputAccepted = from_payload(payload)?;
                    // The host reports applied steering on this same frame:
                    // the payload names the steered message, and the envelope
                    // carries no turn id. Reading that as an accepted turn
                    // would replace the running turn with one that never ends.
                    let accepted = envelope_turn_id.as_deref() == Some(decoded.turn_id.as_str());
                    if accepted {
                        event(norte_code_wire::ServerEventKind::InputAccepted(
                            norte_code_wire::InputAccepted {
                                turn_id: decoded.turn_id,
                                queued: decoded.position.is_some(),
                            },
                        ))
                    } else {
                        event(norte_code_wire::ServerEventKind::SteerApplied(
                            norte_code_wire::SteerApplied {
                                ids: vec![decoded.turn_id],
                                messages: decoded
                                    .content
                                    .into_iter()
                                    .filter_map(|part| part.text)
                                    .collect(),
                            },
                        ))
                    }
                }
                FrameKind::HistoryPage => {
                    let decoded: norte_code_wire::HistoryPagePayload = from_payload(payload)?;
                    let has_more = decoded.has_more || decoded.next.is_some();
                    let items = decoded
                        .items
                        .into_iter()
                        .enumerate()
                        .map(|(index, item)| item.into_wire(index))
                        .collect();
                    event(norte_code_wire::ServerEventKind::HistoryPage(
                        norte_code_wire::HistoryPage { items, has_more },
                    ))
                }
                FrameKind::SessionForked => {
                    let decoded: norte_code_wire::SessionForked = from_payload(payload)?;
                    event(norte_code_wire::ServerEventKind::SessionForked(
                        norte_code_wire::SessionForkedEvent {
                            from: norte_code_wire::SessionKey::new(
                                decoded.from_session_id.unwrap_or_default(),
                            ),
                            from_turn_id: decoded.from_turn_id,
                            title: decoded.title,
                        },
                    ))
                }
                FrameKind::HistoryRewound => {
                    let decoded: norte_code_wire::HistoryRewoundPayload = from_payload(payload)?;
                    event(norte_code_wire::ServerEventKind::HistoryRewound(
                        norte_code_wire::HistoryRewoundEvent {
                            to_turn_id: decoded.to_turn_id.unwrap_or_default(),
                            inclusive: decoded.inclusive,
                            rewound_turn_ids: decoded.rewound_turn_ids,
                            side_effects: decoded
                                .side_effects
                                .into_iter()
                                .map(|effect| norte_code_wire::SideEffect {
                                    tool_call_id: effect.tool_call_id,
                                    tool_name: effect.tool_name,
                                    side_effects: serde_json::to_string(&effect.side_effects)
                                        .unwrap_or_default(),
                                })
                                .collect(),
                            workspace_restored: decoded.workspace_restored,
                        },
                    ))
                }
                FrameKind::JobStarted => {
                    let decoded: norte_code_wire::JobInfo = from_payload(payload)?;
                    event(norte_code_wire::ServerEventKind::JobStarted(decoded))
                }
                FrameKind::JobProgressDelta => {
                    let mut decoded: norte_code_wire::JobProgressDelta = from_payload(payload)?;
                    if decoded.job_id.is_empty() {
                        job_id.unwrap_or_default().clone_into(&mut decoded.job_id);
                    }
                    event(norte_code_wire::ServerEventKind::JobProgressDelta(decoded))
                }
                FrameKind::JobFinished => {
                    let decoded: norte_code_wire::JobFinished = from_payload(payload)?;
                    let job = job_info(&decoded);
                    event(norte_code_wire::ServerEventKind::JobFinished(
                        norte_code_wire::JobFinishedEvent {
                            job,
                            triggered_new_turn: decoded.triggered_new_turn,
                            new_turn_id: decoded.new_turn_id.and_then(|id| id.parse().ok()),
                            injected_into_turn_id: decoded
                                .injected_into_turn_id
                                .and_then(|id| id.parse().ok()),
                        },
                    ))
                }
                FrameKind::ChildSessionStarted => {
                    let started: norte_code_wire::ChildSessionStarted = from_payload(payload)?;
                    event(norte_code_wire::ServerEventKind::ChildSessionStarted(
                        started,
                    ))
                }
                FrameKind::ChildSessionUpdated => {
                    let updated: norte_code_wire::ChildSessionUpdated = from_payload(payload)?;
                    event(norte_code_wire::ServerEventKind::ChildSessionUpdated(
                        updated,
                    ))
                }
                FrameKind::JobListResult => {
                    let decoded: norte_code_wire::JobList = from_payload(payload)?;
                    let jobs = decoded.jobs;
                    event(norte_code_wire::ServerEventKind::JobList(
                        norte_code_wire::JobListEvent { jobs },
                    ))
                }
                FrameKind::Error => {
                    let decoded: ErrorPayload = from_payload(payload)?;
                    let code = decoded.code.to_ascii_lowercase();
                    let code = serde_json::from_value(serde_json::Value::String(code))
                        .unwrap_or(norte_code_wire::ErrorCode::Internal);
                    event(norte_code_wire::ServerEventKind::Error(
                        norte_code_wire::ErrorEvent {
                            code,
                            message: decoded.message,
                        },
                    ))
                }
                FrameKind::Other => return Ok(None),
            }
        }
    };
    Ok(Some(kind))
}

#[derive(Debug, serde::Deserialize)]
struct RetryScheduledExtension {
    turn_id: u64,
    attempt: u32,
    #[serde(default)]
    delay_ms: u64,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, serde::Deserialize)]
struct RetryStartedExtension {
    turn_id: u64,
    attempt: u32,
}

/// Decodes an extension frame the host writes with a standard payload.
///
/// The host sends `norte_code.<event>` frames; when the event has a standard
/// shape it travels bare, and when it does not the payload is the canonical
/// one (with an `event` tag), which the canonical path decodes. This handles
/// the bare half, so no frame depends on a second, mirrored copy of the event.
fn extension_event(
    name: &str,
    payload: Value,
) -> Result<Option<norte_code_wire::ServerEventKind>, ClientError> {
    use norte_code_wire::ServerEventKind as Kind;
    if payload.get("event").is_some() {
        return Ok(None);
    }
    let tag = name.rsplit('.').next().unwrap_or(name);
    let kind = match tag {
        "session_todos" => {
            let todos: norte_code_wire::SessionTodosEvent = from_payload(payload)?;
            Kind::SessionTodos(todos)
        }
        "session_stats" => {
            let stats: norte_code_wire::SessionStatsEvent = from_payload(payload)?;
            Kind::SessionStats(stats)
        }
        "compaction_finished" => {
            let finished: norte_code_wire::CompactionFinished = from_payload(payload)?;
            let compacted = finished
                .compacted
                .unwrap_or_else(|| finished.error.is_none() && finished.summary.is_some());
            Kind::CompactionFinished(norte_code_wire::CompactionFinishedEvent {
                compacted,
                norte_session: None,
                summary: finished.summary,
                error: finished.error,
            })
        }
        "agent_changed" | "model_changed" => {
            let changed: norte_code_wire::AgentChanged = from_payload(payload)?;
            // The extension names the pair as the agent that takes over:
            // provider in `id`, model in `version`.
            Kind::ModelChanged(norte_code_wire::ModelChanged {
                provider: changed.to_agent.id,
                model: changed.to_agent.version,
            })
        }
        "model_queued" => {
            let changed: norte_code_wire::AgentChanged = from_payload(payload)?;
            Kind::ModelQueued(norte_code_wire::ModelQueued {
                provider: changed.to_agent.id,
                model: changed.to_agent.version,
            })
        }
        "jobs_stopped" => {
            let stopped: norte_code_wire::JobsStoppedEvent = from_payload(payload)?;
            Kind::JobsStopped(stopped)
        }
        "retry_scheduled" => {
            let decoded: RetryScheduledExtension = from_payload(payload)?;
            Kind::RetryScheduled(norte_code_wire::RetryScheduled {
                turn: decoded.turn_id,
                attempt: decoded.attempt,
                delay_ms: decoded.delay_ms,
                reason: decoded.reason,
            })
        }
        "retry_started" => {
            let decoded: RetryStartedExtension = from_payload(payload)?;
            Kind::RetryStarted(norte_code_wire::RetryStarted {
                turn: decoded.turn_id,
                attempt: decoded.attempt,
            })
        }
        _ => return Ok(None),
    };
    Ok(Some(kind))
}

fn is_retired_question_frame(frame: &Envelope<Value>) -> bool {
    match &frame.kind {
        raep_types::FrameType::Extension(name) => {
            matches!(
                name.as_str(),
                "norte_code.question_asked" | "norte_code.question_answered"
            ) || matches!(
                frame.payload.get("event").and_then(Value::as_str),
                Some("question_asked" | "approval_resolved" | "child_awaiting_input")
            )
        }
        raep_types::FrameType::Standard(raep_types::StandardFrameType::ChildSessionUpdated) => {
            frame.payload.get("question").is_some() && frame.payload.get("state").is_none()
        }
        raep_types::FrameType::Standard(_) => false,
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) fn server_event_from_frame(
    frame: &Envelope<Value>,
) -> Result<Option<ServerEvent>, ClientError> {
    if frame.version != raep_types::WIRE_VERSION {
        return Err(ClientError::new(format!(
            "unsupported RAEP wire version `{}`; this client speaks {}",
            frame.version,
            raep_types::WIRE_VERSION
        )));
    }
    if is_retired_question_frame(frame) {
        return Ok(None);
    }
    let session = (!frame.session_id.is_empty())
        .then(|| norte_code_wire::SessionKey::new(frame.session_id.clone()));

    let decode_error = |message: String| {
        Some(ServerEvent {
            request_id: 0,
            session: session.clone(),
            kind: norte_code_wire::ServerEventKind::Error(norte_code_wire::ErrorEvent {
                code: norte_code_wire::ErrorCode::Internal,
                message,
            }),
        })
    };

    let decode_canonical = || -> Result<norte_code_wire::ServerEventKind, ClientError> {
        let canonical = CanonicalPayload::from_value(frame.payload.clone())?;
        let kind = match canonical.kind {
            CanonicalEvent::SessionCreated => {
                let decoded: CanonicalSessionCreated = canonical.decode()?;
                norte_code_wire::ServerEventKind::SessionCreated(norte_code_wire::SessionCreated {
                    title: decoded.title,
                })
            }
            CanonicalEvent::SessionList => {
                let decoded: CanonicalSessionList = canonical.decode()?;
                norte_code_wire::ServerEventKind::SessionList(norte_code_wire::SessionList {
                    sessions: decoded.sessions,
                })
            }
            CanonicalEvent::SessionDeleted => norte_code_wire::ServerEventKind::SessionDeleted,
            CanonicalEvent::SessionForked => {
                let decoded: CanonicalSessionForked = canonical.decode()?;
                norte_code_wire::ServerEventKind::SessionForked(
                    norte_code_wire::SessionForkedEvent {
                        from: norte_code_wire::SessionKey::new(decoded.from),
                        from_turn_id: decoded.from_turn_id,
                        title: decoded.title,
                    },
                )
            }
            CanonicalEvent::TurnStarted => {
                let decoded: CanonicalTurnStarted = canonical.decode()?;
                norte_code_wire::ServerEventKind::TurnStarted(norte_code_wire::TurnStarted {
                    turn: decoded.turn,
                })
            }
            CanonicalEvent::AttachmentState => {
                let decoded: CanonicalAttachmentState = canonical.decode()?;
                norte_code_wire::ServerEventKind::AttachmentState(
                    norte_code_wire::AttachmentStateEvent {
                        client_id: decoded.client_id,
                        revoked: decoded.revoked,
                        mode: decoded.mode,
                        active_turn: decoded.active_turn,
                    },
                )
            }
            CanonicalEvent::SessionPhaseChanged => {
                let decoded: CanonicalSessionPhaseChanged = canonical.decode()?;
                norte_code_wire::ServerEventKind::SessionPhaseChanged(
                    norte_code_wire::events::SessionPhaseChanged {
                        turn: decoded.turn,
                        phase: decoded.phase,
                    },
                )
            }
            CanonicalEvent::TokenDelta => {
                let decoded: CanonicalTokenDelta = canonical.decode()?;
                norte_code_wire::ServerEventKind::Delta(norte_code_wire::DeltaEvent {
                    turn: decoded.turn,
                    delta: decoded.delta,
                })
            }
            CanonicalEvent::Committed => {
                let decoded: CanonicalCommitted = canonical.decode()?;
                norte_code_wire::ServerEventKind::Committed(norte_code_wire::Committed {
                    turn: decoded.turn,
                    version: decoded.version,
                })
            }
            CanonicalEvent::HistoryMessage => {
                let decoded: CanonicalHistoryMessage = canonical.decode()?;
                norte_code_wire::ServerEventKind::MessageReplayed(
                    norte_code_wire::MessageReplayed {
                        index: decoded.index,
                        role: decoded.role,
                        kind: decoded.kind,
                        text: decoded.text,
                        call_id: decoded.call_id,
                    },
                )
            }
            CanonicalEvent::SessionTodos => {
                let decoded: CanonicalSessionTodos = canonical.decode()?;
                norte_code_wire::ServerEventKind::SessionTodos(norte_code_wire::SessionTodosEvent {
                    todos: decoded.todos,
                })
            }
            CanonicalEvent::PlanList => {
                let decoded: CanonicalPlanList = canonical.decode()?;
                norte_code_wire::ServerEventKind::PlanList(norte_code_wire::PlanList {
                    plans: decoded.plans,
                })
            }
            CanonicalEvent::ToolCallStarted => {
                let decoded: CanonicalToolCallStarted = canonical.decode()?;
                norte_code_wire::ServerEventKind::ToolStarted(norte_code_wire::ToolStartedEvent {
                    turn: decoded.turn,
                    call_id: decoded.call_id,
                    tool: decoded.tool,
                    arguments: decoded.arguments,
                    source: decoded.source,
                    origin: decoded.origin,
                })
            }
            CanonicalEvent::JobProgressDelta => {
                let decoded: CanonicalJobProgressDelta = canonical.decode()?;
                norte_code_wire::ServerEventKind::ToolOutput(norte_code_wire::ToolOutputEvent {
                    turn: decoded.turn,
                    call_id: decoded.call_id,
                    tool: decoded.tool,
                    stream: decoded.stream,
                    text: decoded.text,
                    last: decoded.last,
                })
            }
            CanonicalEvent::ToolCallFinished => {
                let decoded: CanonicalToolCallFinished = canonical.decode()?;
                norte_code_wire::ServerEventKind::ToolFinished(norte_code_wire::ToolFinishedEvent {
                    turn: decoded.turn,
                    call_id: decoded.call_id,
                    tool: decoded.tool,
                    is_error: decoded.is_error,
                    error: decoded.error,
                    output: decoded.output,
                    truncated: decoded.truncated,
                    detached: decoded.detached,
                    duration_ms: decoded.duration_ms,
                })
            }
            CanonicalEvent::OutputPartFinished => {
                let decoded: CanonicalOutputPartFinished = canonical.decode()?;
                norte_code_wire::ServerEventKind::OutputPartFinished(
                    norte_code_wire::OutputPartFinished {
                        turn: decoded.turn,
                        part_id: decoded.part_id,
                        index: decoded.index,
                        modality: decoded.modality,
                        bytes: decoded.bytes,
                        sha256: decoded.sha256,
                        blob: decoded.blob,
                        error: decoded.error,
                    },
                )
            }
            CanonicalEvent::RequestCompleted => {
                let decoded: CanonicalRequestCompleted = canonical.decode()?;
                norte_code_wire::ServerEventKind::RequestReconstructed(
                    norte_code_wire::RequestReconstructed {
                        turn: decoded.turn,
                        index: decoded.index,
                        usage: decoded.usage,
                        cost_usd: decoded.cost_usd,
                        truncated: decoded.truncated,
                        duration_ms: decoded.duration_ms,
                        first_token_ms: decoded.first_token_ms,
                        tokens_per_second: decoded.tokens_per_second,
                        cache_hit: decoded.cache_hit,
                        tools: decoded.tools,
                        provider: decoded.provider,
                        model: decoded.model,
                    },
                )
            }
            CanonicalEvent::UserInputAccepted => {
                let decoded: CanonicalUserInputAccepted = canonical.decode()?;
                norte_code_wire::ServerEventKind::SteerApplied(norte_code_wire::SteerApplied {
                    ids: decoded.ids,
                    messages: decoded.messages,
                })
            }
            CanonicalEvent::ProviderRetry => {
                let decoded: CanonicalProviderRetry = canonical.decode()?;
                match decoded.state {
                    CanonicalRetryState::Scheduled => {
                        norte_code_wire::ServerEventKind::RetryScheduled(
                            norte_code_wire::RetryScheduled {
                                turn: decoded.turn,
                                attempt: decoded.attempt,
                                delay_ms: decoded.delay_ms.unwrap_or_default(),
                                reason: decoded.reason.unwrap_or_default(),
                            },
                        )
                    }
                    CanonicalRetryState::Started => norte_code_wire::ServerEventKind::RetryStarted(
                        norte_code_wire::RetryStarted {
                            turn: decoded.turn,
                            attempt: decoded.attempt,
                        },
                    ),
                }
            }
            CanonicalEvent::AgentChanged => {
                let decoded: CanonicalAgentChanged = canonical.decode()?;
                match decoded.change {
                    AgentChange::ModelChanged => norte_code_wire::ServerEventKind::ModelChanged(
                        norte_code_wire::ModelChanged {
                            provider: decoded.provider.unwrap_or_default(),
                            model: decoded.model.unwrap_or_default(),
                        },
                    ),
                    AgentChange::ModelQueued => norte_code_wire::ServerEventKind::ModelQueued(
                        norte_code_wire::ModelQueued {
                            provider: decoded.provider.unwrap_or_default(),
                            model: decoded.model.unwrap_or_default(),
                        },
                    ),
                    AgentChange::ReasoningDowngraded => {
                        let Some(norte_code_wire::AgentChangeDetails::ReasoningDowngraded(details)) =
                            decoded.details
                        else {
                            return Err(ClientError::new(
                                "reasoning_downgraded requires reasoning details",
                            ));
                        };
                        norte_code_wire::ServerEventKind::ReasoningDowngraded(details)
                    }
                    AgentChange::CatalogUpdated => {
                        let Some(norte_code_wire::AgentChangeDetails::CatalogUpdated(details)) =
                            decoded.details
                        else {
                            return Err(ClientError::new(
                                "catalog_updated requires catalogue details",
                            ));
                        };
                        norte_code_wire::ServerEventKind::CatalogUpdated(
                            norte_code_wire::CatalogUpdated {
                                models: details.models,
                            },
                        )
                    }
                    AgentChange::SecretSaved => norte_code_wire::ServerEventKind::SecretSaved(
                        norte_code_wire::SecretSaved {
                            provider: decoded.provider.unwrap_or_default(),
                        },
                    ),
                    AgentChange::SecretDeleted => norte_code_wire::ServerEventKind::SecretDeleted(
                        norte_code_wire::SecretDeleted {
                            provider: decoded.provider.unwrap_or_default(),
                        },
                    ),
                    AgentChange::SkillsUpdated => {
                        let Some(norte_code_wire::AgentChangeDetails::SkillsUpdated(details)) =
                            decoded.details
                        else {
                            return Err(ClientError::new("skills_updated requires skills details"));
                        };
                        norte_code_wire::ServerEventKind::SkillsUpdated(
                            norte_code_wire::SkillsUpdated {
                                skills: details.skills,
                            },
                        )
                    }
                }
            }
            CanonicalEvent::AgentCatalog { kind } => {
                match kind {
                    CatalogKind::Models => {
                        let decoded: CanonicalAgentCatalog<Vec<norte_code_wire::ModelInfo>> =
                            canonical.decode()?;
                        norte_code_wire::ServerEventKind::ModelList(norte_code_wire::ModelList {
                            models: decoded.entries,
                        })
                    }
                    CatalogKind::Skills => {
                        let decoded: CanonicalAgentCatalog<SkillCatalogEntries> =
                            canonical.decode()?;
                        norte_code_wire::ServerEventKind::SkillList(norte_code_wire::SkillList {
                            skills: decoded.entries.skills,
                            warnings: decoded.entries.warnings,
                        })
                    }
                    CatalogKind::Plans => {
                        // The host names the session's plans with the same
                        // `agent_catalog` envelope the other catalogues use;
                        // decoding them here is what makes the plans page
                        // show anything at all.
                        let decoded: CanonicalAgentCatalog<Vec<norte_code_wire::PlanSummary>> =
                            canonical.decode()?;
                        norte_code_wire::ServerEventKind::PlanList(norte_code_wire::PlanList {
                            plans: decoded.entries,
                        })
                    }
                    CatalogKind::Providers => {
                        let decoded: CanonicalAgentCatalog<norte_code_wire::CatalogDetailPayload> =
                            canonical.decode()?;
                        norte_code_wire::ServerEventKind::CatalogDetail(
                            norte_code_wire::CatalogDetail {
                                providers: decoded.entries.providers,
                                models: decoded.entries.models,
                            },
                        )
                    }
                }
            }
            CanonicalEvent::SessionRenamed => {
                let decoded: CanonicalSessionRenamed = canonical.decode()?;
                norte_code_wire::ServerEventKind::SessionRenamed(norte_code_wire::SessionRenamed {
                    title: decoded.title,
                })
            }
            CanonicalEvent::SessionStats => {
                let decoded: CanonicalSessionStats = canonical.decode()?;
                norte_code_wire::ServerEventKind::SessionStats(norte_code_wire::SessionStatsEvent {
                    input_tokens: decoded.input_tokens,
                    output_tokens: decoded.output_tokens,
                    cache_read_tokens: decoded.cache_read_tokens,
                    cache_write_tokens: decoded.cache_write_tokens,
                    cost_usd: decoded.cost_usd,
                    requests: decoded.requests,
                    context_used: decoded.context_used,
                    context_window: decoded.context_window,
                })
            }
            CanonicalEvent::JobList => {
                let decoded: CanonicalJobList = canonical.decode()?;
                norte_code_wire::ServerEventKind::JobList(norte_code_wire::JobListEvent {
                    jobs: decoded.jobs,
                })
            }
            CanonicalEvent::TurnStateChanged => {
                let decoded: CanonicalTurnStateChanged = canonical.decode()?;
                let state = decoded.state;
                let turn = decoded.turn;
                let require_turn = || {
                    turn.ok_or_else(|| {
                        ClientError::new("turn_state_changed omitted its active turn id")
                    })
                };
                match state.state {
                    CanonicalTurnState::Queued => {
                        norte_code_wire::ServerEventKind::TurnPhase(norte_code_wire::TurnPhase {
                            turn: require_turn()?,
                            phase: norte_code_wire::TurnPhaseName::Queued,
                        })
                    }
                    CanonicalTurnState::CallingProvider => {
                        norte_code_wire::ServerEventKind::TurnPhase(norte_code_wire::TurnPhase {
                            turn: require_turn()?,
                            phase: norte_code_wire::TurnPhaseName::CallingProvider,
                        })
                    }
                    CanonicalTurnState::ExecutingTool => {
                        norte_code_wire::ServerEventKind::TurnPhase(norte_code_wire::TurnPhase {
                            turn: require_turn()?,
                            phase: norte_code_wire::TurnPhaseName::ExecutingTool,
                        })
                    }
                    CanonicalTurnState::AwaitingApproval => {
                        norte_code_wire::ServerEventKind::TurnPhase(norte_code_wire::TurnPhase {
                            turn: require_turn()?,
                            phase: norte_code_wire::TurnPhaseName::AwaitingApproval,
                        })
                    }
                    CanonicalTurnState::Started
                    | CanonicalTurnState::Reasoning
                    | CanonicalTurnState::Responding
                    | CanonicalTurnState::PreparingTool
                    | CanonicalTurnState::Compacting
                    | CanonicalTurnState::Retrying => {
                        let phase = match state.state {
                            CanonicalTurnState::Started => norte_code_wire::TurnPhaseName::Started,
                            CanonicalTurnState::Reasoning => {
                                norte_code_wire::TurnPhaseName::Reasoning
                            }
                            CanonicalTurnState::Responding => {
                                norte_code_wire::TurnPhaseName::Responding
                            }
                            CanonicalTurnState::PreparingTool => {
                                norte_code_wire::TurnPhaseName::PreparingTool
                            }
                            CanonicalTurnState::Compacting => {
                                norte_code_wire::TurnPhaseName::Compacting
                            }
                            CanonicalTurnState::Retrying => {
                                norte_code_wire::TurnPhaseName::Retrying
                            }
                            CanonicalTurnState::Queued
                            | CanonicalTurnState::CallingProvider
                            | CanonicalTurnState::ExecutingTool
                            | CanonicalTurnState::AwaitingApproval
                            | CanonicalTurnState::Finished
                            | CanonicalTurnState::Stopped => {
                                return Err(ClientError::new(
                                    "turn state cannot be converted to an active phase",
                                ));
                            }
                        };
                        norte_code_wire::ServerEventKind::TurnPhase(norte_code_wire::TurnPhase {
                            turn: require_turn()?,
                            phase,
                        })
                    }
                    CanonicalTurnState::Finished => norte_code_wire::ServerEventKind::TurnFinished(
                        norte_code_wire::TurnFinished {
                            turn: require_turn()?,
                            phase: state.phase.ok_or_else(|| {
                                ClientError::new("finished turn omitted its phase")
                            })?,
                            committed: state.committed.ok_or_else(|| {
                                ClientError::new("finished turn omitted its commit status")
                            })?,
                            output_schema_valid: None,
                        },
                    ),
                    CanonicalTurnState::Stopped => norte_code_wire::ServerEventKind::TurnStopped(
                        norte_code_wire::TurnStopped {
                            reason: state.reason.unwrap_or_default(),
                        },
                    ),
                }
            }
            CanonicalEvent::ContextUpdate => {
                let decoded: CanonicalContextUpdate = canonical.decode()?;
                match decoded.state {
                    CanonicalContextState::Started => {
                        norte_code_wire::ServerEventKind::CompactionStarted(
                            norte_code_wire::CompactionStarted {
                                reason: decoded.reason.unwrap_or_default(),
                            },
                        )
                    }
                    CanonicalContextState::Finished => {
                        norte_code_wire::ServerEventKind::CompactionFinished(
                            norte_code_wire::CompactionFinishedEvent {
                                compacted: decoded.compacted.unwrap_or(false),
                                norte_session: decoded.norte_session,
                                summary: decoded.summary,
                                error: decoded.error,
                            },
                        )
                    }
                }
            }
            CanonicalEvent::CostUpdated => {
                let decoded: CanonicalCostUpdated = canonical.decode()?;
                norte_code_wire::ServerEventKind::CostUpdated(norte_code_wire::CostUpdated {
                    total_usd: decoded.total_usd,
                    requests: decoded.requests,
                })
            }
            CanonicalEvent::CostNotReported => {
                let decoded: CanonicalCostNotReported = canonical.decode()?;
                norte_code_wire::ServerEventKind::CostNotReported(
                    norte_code_wire::CostNotReported {
                        requests: decoded.requests,
                    },
                )
            }
            CanonicalEvent::PluginList => {
                let decoded: CanonicalPluginList = canonical.decode()?;
                norte_code_wire::ServerEventKind::PluginList(norte_code_wire::PluginList {
                    plugins: decoded.plugins,
                })
            }
            CanonicalEvent::PluginCommandCompleted => {
                let decoded: CanonicalPluginCommandCompleted = canonical.decode()?;
                norte_code_wire::ServerEventKind::PluginCommandCompleted(
                    norte_code_wire::PluginCommandCompleted {
                        command: decoded.command,
                        message: decoded.message,
                    },
                )
            }
            CanonicalEvent::PluginChanged => {
                let decoded: CanonicalPluginChanged = canonical.decode()?;
                norte_code_wire::ServerEventKind::PluginChanged(norte_code_wire::PluginChanged {
                    operation: decoded.operation,
                    name: decoded.name,
                })
            }
            CanonicalEvent::PluginProgress => {
                let decoded: CanonicalPluginProgress = canonical.decode()?;
                norte_code_wire::ServerEventKind::PluginProgress(norte_code_wire::PluginProgress {
                    operation: decoded.operation,
                    step: decoded.step,
                    total: decoded.total,
                    stage: decoded.stage,
                })
            }
            CanonicalEvent::ServiceData { kind } => match kind {
                ServiceDataKind::Telemetry => {
                    let decoded: CanonicalServiceData<Vec<norte_code_wire::TelemetryRecord>> =
                        canonical.decode()?;
                    norte_code_wire::ServerEventKind::Telemetry(norte_code_wire::Telemetry {
                        records: decoded.data,
                    })
                }
                ServiceDataKind::TelemetryOverview => {
                    let decoded: CanonicalServiceData<Box<norte_code_wire::TelemetryOverview>> =
                        canonical.decode()?;
                    norte_code_wire::ServerEventKind::TelemetryOverview(
                        norte_code_wire::TelemetryOverviewEvent {
                            overview: decoded.data,
                        },
                    )
                }
                ServiceDataKind::ToolList => {
                    let decoded: CanonicalServiceData<Vec<norte_code_wire::ToolInfo>> =
                        canonical.decode()?;
                    norte_code_wire::ServerEventKind::ToolList(norte_code_wire::ToolList {
                        tools: decoded.data,
                    })
                }
                ServiceDataKind::McpList => {
                    let decoded: CanonicalServiceData<norte_code_wire::McpListData> =
                        canonical.decode()?;
                    norte_code_wire::ServerEventKind::McpList(norte_code_wire::McpList {
                        servers: decoded.data.servers,
                        failures: decoded.data.failures,
                    })
                }
            },
            CanonicalEvent::ChildSessionStarted => {
                let decoded: CanonicalChildSessionStarted = canonical.decode()?;
                norte_code_wire::ServerEventKind::ChildSessionStarted(
                    norte_code_wire::ChildSessionStarted {
                        child_session_id: decoded.child_session_id,
                        agent_id: decoded.agent_id,
                        tool_call_id: decoded.tool_call_id,
                        lifetime: decoded.lifetime,
                        task_summary: decoded.task_summary,
                    },
                )
            }
            CanonicalEvent::ChildSessionUpdated => {
                let decoded: CanonicalChildSessionUpdated = canonical.decode()?;
                norte_code_wire::ServerEventKind::ChildSessionUpdated(
                    norte_code_wire::ChildSessionUpdated {
                        child_session_id: decoded.child_session_id,
                        state: decoded.state,
                        phase: decoded.phase,
                        reason: decoded.reason,
                        result: decoded.result,
                        output_schema_valid: decoded.output_schema_valid,
                    },
                )
            }
            CanonicalEvent::DelegatorStateChanged => {
                let decoded: CanonicalDelegatorStateChanged = canonical.decode()?;
                norte_code_wire::ServerEventKind::DelegatorStateChanged(
                    norte_code_wire::DelegatorStateChanged {
                        child_session_id: decoded.child_session_id,
                        delegator_suspended: decoded.delegator_suspended,
                        by: decoded.by,
                        queued_messages: decoded.queued_messages,
                    },
                )
            }
            CanonicalEvent::Error => {
                let decoded: CanonicalError = canonical.decode()?;
                norte_code_wire::ServerEventKind::Error(norte_code_wire::ErrorEvent {
                    code: decoded.code,
                    message: decoded.message,
                })
            }
            CanonicalEvent::PluginMessageInjected
            | CanonicalEvent::PluginMessageRejected
            | CanonicalEvent::JobsStopped
            | CanonicalEvent::JobStarted
            | CanonicalEvent::DetachedJobProgress
            | CanonicalEvent::JobFinished
            | CanonicalEvent::MediaPartCompleted
            | CanonicalEvent::SessionExportReady
            | CanonicalEvent::ImportResult
            | CanonicalEvent::HistoryPage
            | CanonicalEvent::HistoryRewound
            | CanonicalEvent::OutputPartStarted => {
                return Err(ClientError::new(
                    "RAEP canonical event is not supported by this client decoder",
                ));
            }
        };
        Ok(kind)
    };

    // A canonical frame that fails to decode is a wire error, not a reason
    // to fall back to the extension: silently splicing in the compatibility
    // copy would hide a server that stopped following the spec.
    if matches!(frame.kind, raep_types::FrameType::Standard(_)) {
        return standard_event_from_frame(frame);
    }
    if let raep_types::FrameType::Extension(name) = &frame.kind
        && let Some(kind) = extension_event(name, frame.payload.clone())?
    {
        return Ok(Some(ServerEvent {
            request_id: 0,
            session,
            kind,
        }));
    }
    if let raep_types::FrameType::Extension(name) = &frame.kind
        && frame.payload.get("event").is_none()
    {
        return Ok(decode_error(format!(
            "unsupported RAEP extension event `{name}`"
        )));
    }
    match decode_canonical() {
        Ok(kind) => Ok(Some(ServerEvent {
            request_id: 0,
            session,
            kind,
        })),
        Err(error) => Ok(decode_error(error.to_string())),
    }
}

#[cfg(feature = "native")]
pub(crate) fn session_from_request(request: &ClientRequest) -> Option<String> {
    use norte_code_wire::ClientRequestKind;
    let session = match &request.kind {
        ClientRequestKind::ListPlans { session }
        | ClientRequestKind::ForkSession { session, .. }
        | ClientRequestKind::RenameSession { session, .. }
        | ClientRequestKind::DeleteSession { session }
        | ClientRequestKind::CancelTurn { session }
        | ClientRequestKind::StopJobs { session, .. }
        | ClientRequestKind::DetachTurn { session }
        | ClientRequestKind::ListJobs { session }
        | ClientRequestKind::Resume { session, .. }
        | ClientRequestKind::SetModel { session, .. }
        | ClientRequestKind::SetReasoning { session, .. }
        | ClientRequestKind::Compact { session }
        | ClientRequestKind::ListTools {
            session: Some(session),
        }
        | ClientRequestKind::SessionCompact { session, .. }
        | ClientRequestKind::ContextPin { session, .. }
        | ClientRequestKind::SessionRewind { session, .. }
        | ClientRequestKind::HistoryGet { session, .. }
        | ClientRequestKind::SessionExport { session, .. }
        | ClientRequestKind::RunCommand { session, .. } => Some(session),
        ClientRequestKind::SendMessage { session, .. }
        | ClientRequestKind::CostReport { session } => session.as_ref(),
        ClientRequestKind::ListMcp
        | ClientRequestKind::RefreshMcp
        | ClientRequestKind::ListTelemetry { .. }
        | ClientRequestKind::ListTelemetryOverview { .. }
        | ClientRequestKind::ConfigureAgent { .. }
        | ClientRequestKind::CreateSession { .. }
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
        | ClientRequestKind::SessionImport { .. }
        | ClientRequestKind::SaveSecret { .. }
        | ClientRequestKind::DeleteSecret { .. } => None,
    }?;
    Some(session.as_str().to_owned())
}
