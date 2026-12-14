//! Replay canonical history as public session events.
use super::{
    MessageRole, REPLAY_MESSAGES, ServerEvent, ServerEventKind, Service, ServiceError, SessionKey,
};

impl Service {
    /// Public recent messages from canonical node ranges, never the model's seeded input.
    pub(in crate::service) async fn retained_replay(
        &self,
        request_id: u64,
        key: &SessionKey,
    ) -> Result<(Vec<ServerEvent>, bool), ServiceError> {
        let (rows, gap) = self.transcript_index_until(key, u64::MAX).await?;
        let start = rows.len().saturating_sub(REPLAY_MESSAGES);
        let mut events = Vec::new();
        let mut index = 0_u64;
        for row in rows.into_iter().skip(start) {
            for (_, role, kind, text, _, _, call_id) in self.history_node(row.id, row.turn).await? {
                if matches!(role, MessageRole::System | MessageRole::Developer) {
                    continue;
                }
                index = index.saturating_add(1);
                events.push(ServerEvent::new(
                    request_id,
                    Some(key.clone()),
                    ServerEventKind::MessageReplayed(norte_code_wire::MessageReplayed {
                        index,
                        role,
                        kind,
                        text,
                        call_id,
                    }),
                ));
            }
        }
        Ok((events, gap))
    }

    pub(in crate::service) async fn recent_replay_events(
        &self,
        request_id: u64,
        key: &SessionKey,
    ) -> Vec<ServerEvent> {
        match self.retained_replay(request_id, key).await {
            Ok((mut events, gap)) => {
                if gap {
                    events.push(ServerEvent::new(
                        request_id,
                        Some(key.clone()),
                        ServerEventKind::HistoryPage(norte_code_wire::HistoryPage {
                            earlier_history_unavailable: true,
                            items: Vec::new(),
                            has_more: false,
                            next: None,
                        }),
                    ));
                }
                events
            }
            Err(error) => vec![ServerEvent::error(
                request_id,
                Some(key.clone()),
                norte_code_wire::ErrorCode::Internal,
                error.to_string(),
            )],
        }
    }
}
