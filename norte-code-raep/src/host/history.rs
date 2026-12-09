//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::*;

impl NorteCodeRaepHost {
    /// History page request (RFC 16): one page of the session's history.
    ///
    /// The service answers history reads as `MessageReplayed` events; the
    /// host gathers those into a stable, cursor-paginated history page.
    pub(crate) async fn history_get(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id).await?;
        let request: HistoryGetRequest = serde_json::from_value(frame.payload.clone())?;
        let before_turn = request
            .before_turn_id
            .as_deref()
            .map(|id| id.strip_prefix("turn_").unwrap_or(id).parse::<u64>())
            .transpose()
            .map_err(|_| HostError::InvalidFrame("before_turn_id must name a turn".to_owned()))?;
        let limit = history_limit(request.limit)?;
        let active = self
            .runtime
            .service
            .session_history_with_provenance(&SessionKey::new(frame.session_id.clone()))
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        // The system prompt is the agent's own preamble, not something either
        // side said in the conversation: a client that draws it shows the
        // person a wall of instructions before their first message. It stays
        // in the engine's history; it just does not belong in a transcript.
        let mut history: Vec<_> = active
            .into_iter()
            .filter(|(_, role, _, _, _, _, _)| {
                !matches!(
                    role,
                    norte_code_wire::MessageRole::System | norte_code_wire::MessageRole::Developer
                )
            })
            .map(|(turn, role, kind, text, timestamp, origin, call_id)| {
                let item = history_payload(ReplayedHistory {
                    turn,
                    role,
                    kind,
                    text,
                    timestamp,
                    origin,
                    call_id,
                });
                (item, false)
            })
            .collect();
        if request.include_rewound {
            let rewound = self
                .runtime
                .service
                .session_rewound_history_with_turns(&SessionKey::new(frame.session_id.clone()))
                .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
            history.extend(rewound.into_iter().map(
                |(turn, role, kind, text, timestamp, call_id)| {
                    let item = history_payload(ReplayedHistory {
                        turn,
                        role,
                        kind,
                        text,
                        timestamp,
                        origin: None,
                        call_id,
                    });
                    (item, true)
                },
            ));
        }
        let history = order_history(history);
        if let Some(before) = before_turn
            && !history
                .iter()
                .any(|(item, _)| parse_turn(item.turn_id.as_deref()) == Some(before))
        {
            return Err(HostError::InvalidFrame(format!(
                "TURN_NOT_FOUND: `{}` is not in this session's indexed history",
                request.before_turn_id.as_deref().unwrap_or_default()
            )));
        }
        let mut eligible: Vec<_> = history
            .into_iter()
            .filter(
                |(item, _)| match (before_turn, parse_turn(item.turn_id.as_deref())) {
                    (Some(before), Some(turn)) => turn < before,
                    (Some(_), None) => false,
                    (None, _) => true,
                },
            )
            .collect();
        let has_more = eligible.len() > limit;
        if has_more {
            eligible.drain(..eligible.len().saturating_sub(limit));
        }
        let items: Vec<norte_code_wire::HistoryItemPayload> = eligible
            .into_iter()
            .map(|(item, rewound)| norte_code_wire::HistoryItemPayload { rewound, ..item })
            .collect();
        Ok(vec![
            self.emit(
                &frame.session_id,
                StandardFrameType::HistoryPage,
                payload(norte_code_wire::HistoryPagePayload {
                    items,
                    has_more,
                    next: None,
                }),
            )
            .await?,
        ])
    }
    pub(crate) async fn rewind(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id).await?;
        let request: RewindRequest = serde_json::from_value(frame.payload.clone())?;
        let restore_workspace =
            request.workspace == Some(norte_code_wire::RewindWorkspace::Restore);
        let rewound_turn_ids = self
            .runtime
            .service
            .rewind_session(
                &SessionKey::new(frame.session_id.clone()),
                &request.to_turn_id,
                request.inclusive,
                request.cancel_pending,
                restore_workspace,
            )
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        let side_effects = self
            .runtime
            .service
            .rewound_tool_calls(
                &SessionKey::new(frame.session_id.clone()),
                &rewound_turn_ids,
            )
            .into_iter()
            .map(|effect| norte_code_wire::HistorySideEffectPayload {
                tool_call_id: effect.tool_call_id,
                tool_name: effect.tool_name,
                // No tool declares its effects yet, and the honest reading of
                // "we do not know" is the widest one: the call may have
                // touched the workspace. The name and arguments travel with
                // it so the reader can judge.
                side_effects: raep_types::ToolSideEffects::Local,
            })
            .collect();
        Ok(vec![
            self.emit(
                &frame.session_id,
                StandardFrameType::HistoryRewound,
                payload(norte_code_wire::HistoryRewoundPayload {
                    to_turn_id: Some(request.to_turn_id),
                    inclusive: request.inclusive,
                    rewound_turn_ids,
                    side_effects,
                    workspace_restored: false,
                }),
            )
            .await?,
        ])
    }
    /// Session fork (RFC 18.1): copy a session's history into a new root
    /// session. Maps onto `ForkSession`; the new session id comes back on
    /// the `SESSION_FORKED` event.
    pub(crate) async fn fork(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id).await?;
        let request: ForkRequest = serde_json::from_value(frame.payload.clone())?;
        self.submit_service(
            &frame.session_id,
            ClientRequestKind::ForkSession {
                session: SessionKey::new(frame.session_id.clone()),
                title: request.title,
                from_turn_id: request.from_turn_id,
                inclusive: request.inclusive,
                carry_usage: request.carry_usage,
                agent_id: request.agent_id,
                include: request.include,
            },
        )
        .await
    }
    /// Session compaction (RFC 18.3): trigger context compaction now.
    /// Maps onto `Compact`; the `HISTORY_COMPACTED` notification follows.
    pub(crate) async fn compact(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id).await?;
        self.submit_service(
            &frame.session_id,
            ClientRequestKind::Compact {
                session: SessionKey::new(frame.session_id.clone()),
            },
        )
        .await
    }
    /// Context pins (RFC 18.5): pin or unpin turns so they stay verbatim
    /// through compaction. The pins are held by the service in the
    /// session's stored stats, so they persist and the compaction seed
    /// sees them; the host forwards the request so the client-facing
    /// `CONTEXT_UPDATED` echoes exactly what the service recorded. The
    /// service refuses the request rather than letting the list grow past
    /// the pin cap, and the host echoes that refusal.
    pub(crate) async fn context_pin(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id).await?;
        let pinned = frame
            .payload
            .get("pinned")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let turn_ids: Vec<String> = frame
            .payload
            .get("turn_ids")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        if turn_ids.is_empty() {
            return Err(HostError::InvalidFrame(
                "CONTEXT_PIN requires turn_ids".to_owned(),
            ));
        }
        let key = SessionKey::new(frame.session_id.clone());
        let pinned_turn_ids = self
            .runtime
            .service
            .pin_turns(&key, &turn_ids, pinned)
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        Ok(vec![
            self.emit(
                &frame.session_id,
                StandardFrameType::ContextUpdated,
                payload(ContextUpdatedPayload { pinned_turn_ids }),
            )
            .await?,
        ])
    }
}

/// Orders a history the way it happened.
///
/// The service returns the history in order. A message the host injects
/// between turns carries no turn of its own, and numbering the turns would
/// put it before every turn: it belongs to the turn it follows. The list is
/// walked in order so each message without a turn inherits the turn of the
/// message before it.
pub(crate) fn order_history(
    history: Vec<(norte_code_wire::HistoryItemPayload, bool)>,
) -> Vec<(norte_code_wire::HistoryItemPayload, bool)> {
    // A message with no turn of its own belongs to the turn before it.
    let mut current_turn = 0_u64;
    let mut ordered: Vec<_> = history
        .into_iter()
        .map(|(item, rewound)| {
            if let Some(turn) = parse_turn(item.turn_id.as_deref()) {
                current_turn = turn;
            }
            (current_turn, item, rewound)
        })
        .collect();
    ordered.sort_by_key(|(turn, item, _)| (*turn, item.timestamp));
    ordered
        .into_iter()
        .map(|(_, item, rewound)| (item, rewound))
        .collect()
}

/// The page size, bounded: a request that asks for all history is refused.
fn history_limit(limit: Option<u64>) -> Result<usize, HostError> {
    let limit = usize::try_from(limit.unwrap_or(50)).unwrap_or(usize::MAX);
    if !(1..=100).contains(&limit) {
        return Err(HostError::InvalidFrame(
            "HISTORY_GET limit must be between 1 and 100".to_owned(),
        ));
    }
    Ok(limit)
}

/// One replayed history entry, with what the wire carries for it.
struct ReplayedHistory {
    turn: Option<u64>,
    role: norte_code_wire::MessageRole,
    kind: norte_code_wire::ReplayedKind,
    text: String,
    timestamp: i64,
    origin: Option<Value>,
    call_id: Option<String>,
}

/// The wire form of one replayed entry.
fn history_payload(item: ReplayedHistory) -> norte_code_wire::HistoryItemPayload {
    norte_code_wire::HistoryItemPayload {
        turn_id: item.turn.map(|turn| format!("turn_{turn}")),
        role: Some(item.role),
        kind: Some(history_kind(item.role, item.kind)),
        content: norte_code_wire::HistoryContentPayload::Text(item.text),
        timestamp: item.timestamp,
        origin: item.origin,
        rewound: false,
        truncated: None,
        id: None,
        call_id: item.call_id,
    }
}

/// The history kind a replayed part maps to.
fn history_kind(
    role: norte_code_wire::MessageRole,
    kind: norte_code_wire::ReplayedKind,
) -> norte_code_wire::HistoryItemKind {
    use norte_code_wire::{HistoryItemKind, ReplayedKind};
    match kind {
        ReplayedKind::Text => role.history_item(),
        ReplayedKind::Reasoning => HistoryItemKind::Reasoning,
        ReplayedKind::ToolCall => HistoryItemKind::ToolCall,
        ReplayedKind::ToolResult => HistoryItemKind::ToolResult,
        ReplayedKind::Refusal => HistoryItemKind::Refusal,
    }
}

/// The turn number a wire turn id names.
fn parse_turn(turn_id: Option<&str>) -> Option<u64> {
    turn_id.and_then(|id| id.strip_prefix("turn_").unwrap_or(id).parse().ok())
}
