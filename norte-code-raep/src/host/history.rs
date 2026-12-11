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
        mut frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id)?;
        let request = match serde_json::from_value(std::mem::take(&mut frame.payload))? {
            window::Get::Turn(request) => request,
            window::Get::Items(request) => return self.item_history_reply(frame, request).await,
        };
        let key = SessionKey::new(frame.session_id.clone());
        let before_turn = request
            .before_turn_id
            .as_deref()
            .map(|id| {
                self.runtime
                    .service
                    .history_turn_number(&key, id)
                    .or_else(|| {
                        request
                            .include_rewound
                            .then(|| self.runtime.service.archived_turn_number(&key, id))
                            .flatten()
                    })
                    .ok_or_else(|| {
                        HostError::InvalidFrame(
                            "TURN_NOT_FOUND: before_turn_id is unknown for this session".to_owned(),
                        )
                    })
            })
            .transpose()?;
        let limit = history_limit(request.limit)?;
        let (mut history, cursor_in_active_history, frontier) = self
            .runtime
            .service
            .transcript_page_candidates(&key, before_turn, limit)
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        if request.include_rewound {
            let rewound = self
                .runtime
                .service
                .session_rewound_history_with_turns(&SessionKey::new(frame.session_id.clone()))
                .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
            history.extend(rewound.into_iter().map(
                |(turn, role, kind, text, timestamp, call_id)| {
                    let mut item = payloads::history_item_value(payloads::HistoryItemView {
                        turn,
                        role,
                        kind,
                        text,
                        timestamp,
                        origin: None,
                        rewound: true,
                        call_id,
                    });
                    item.turn_id = turn
                        .and_then(|n| self.runtime.service.public_turn_id(&key, n))
                        .map(|id| id.to_string());
                    (turn, item)
                },
            ));
        }
        let mut page = pagination::page(history, before_turn, limit, cursor_in_active_history)?;
        if frontier && !page.has_more {
            page.earlier_history_unavailable = true;
        }
        Ok(vec![
            self.emit(
                &frame.session_id,
                StandardFrameType::HistoryPage,
                payload(page),
            )
            .await?,
        ])
    }
    pub(crate) async fn rewind(
        &self,
        frame: Envelope<Value>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        self.require_attached(&frame.session_id)?;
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
        self.require_attached(&frame.session_id)?;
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
        self.require_attached(&frame.session_id)?;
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
        self.require_attached(&frame.session_id)?;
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

mod pagination;
mod window;

/// The page size, bounded: a request that asks for all history is refused.
fn history_limit(limit: Option<u64>) -> Result<usize, HostError> {
    let limit = limit.unwrap_or(50);
    if !(1..=norte_code_wire::HISTORY_PAGE_MAX_ITEMS).contains(&limit) {
        return Err(HostError::InvalidFrame(
            "HISTORY_GET limit must be between 1 and 100".to_owned(),
        ));
    }
    usize::try_from(limit).map_err(|_| HostError::InvalidFrame("unsupported history limit".into()))
}
