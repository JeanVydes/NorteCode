//! Index cheap graph identities first; read message bodies only in the requested window.
use super::{replay_text, role_name};
use crate::service::{Service, ServiceError, plugin_message_provenance};
use norte::NodeId;
use norte_code_wire::{
    HistoryContentPayload, HistoryItemPayload, MessageRole, ReplayedKind, SessionKey,
};
use std::collections::HashMap;

mod items;
mod segments;

type ReplayRow = (
    Option<u64>,
    MessageRole,
    ReplayedKind,
    String,
    i64,
    Option<serde_json::Value>,
    Option<String>,
);

pub(super) struct IndexedNode {
    pub(super) id: NodeId,
    pub(super) turn: Option<u64>,
    group: Option<u64>,
}

impl Service {
    pub(super) async fn transcript_index(
        &self,
        key: &SessionKey,
    ) -> Result<Vec<IndexedNode>, ServiceError> {
        let (rows, gap) = self.transcript_index_until(key, u64::MAX).await?;
        if gap {
            return Err(Self::legacy_history_gap());
        }
        Ok(rows)
    }

    pub(super) async fn transcript_index_until(
        &self,
        key: &SessionKey,
        turn_ceiling: u64,
    ) -> Result<(Vec<IndexedNode>, bool), ServiceError> {
        let boundaries = self
            .sessions
            .read(key, |record| record.durable.turn_boundaries.clone())
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        // Repeated heads can arise from empty turns. The original reader
        // attributed a shared head to the first boundary to reference it.
        let mut ends = HashMap::new();
        for bound in boundaries.into_iter().filter(|b| b.turn <= turn_ceiling) {
            if let Some(head) = bound.head {
                ends.entry((bound.session, head)).or_insert(bound.turn);
            }
        }
        let (segments, gap) = self.sealed_segments(key).await?;
        let mut indexed = Vec::new();
        let mut group = None;
        for segment in segments {
            let mut turn = segment.open_turn.filter(|t| *t <= turn_ceiling);
            let start = indexed.len();
            for id in segment.ids.into_iter().rev() {
                turn = ends.get(&(segment.graph, id)).copied().or(turn);
                indexed.push(IndexedNode {
                    id,
                    turn,
                    group: None,
                });
            }
            if let Some(segment) = indexed.get_mut(start..) {
                segment.reverse();
                for row in segment {
                    group = row.turn.or(group);
                    row.group = group;
                }
            }
        }
        Ok((indexed, gap))
    }

    pub(super) async fn history_node(
        &self,
        id: NodeId,
        turn: Option<u64>,
    ) -> Result<Vec<ReplayRow>, ServiceError> {
        let node = self.store.node(id).await?;
        let provenance = node.metadata.get("provenance").cloned().or_else(|| {
            plugin_message_provenance::from_message(&node.message)
                .and_then(|origin| serde_json::to_value(origin).ok())
        });
        Ok(replay_text(&node.message)
            .into_iter()
            .map(|(kind, text, call_id)| {
                (
                    turn,
                    role_name(node.message.role),
                    kind,
                    text,
                    node.created_at.timestamp_millis(),
                    provenance.clone(),
                    call_id,
                )
            })
            .collect())
    }

    /// Read enough visible rows to fill the requested page, the rest of its
    /// boundary turn and one earlier visible node as proof of continuation.
    /// The group key is for pagination; an injected message retains its absent turn ID.
    /// The boolean confirms an exclusive cursor in the active graph.
    ///
    /// # Errors
    /// Fails when the session or its durable graph cannot be read.
    pub async fn transcript_candidates(
        &self,
        key: &SessionKey,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<(Option<u64>, HistoryItemPayload)>, bool), ServiceError> {
        let (rows, known, frontier) = self
            .read_transcript_window(key, before, limit, true)
            .await?;
        if frontier {
            return Err(Self::legacy_history_gap());
        }
        Ok((rows, known))
    }

    /// Standard page candidates plus a flag when this page reaches an unprovable older range.
    /// # Errors
    /// Storage and invalid lineage fail rather than returning an apparently complete page.
    pub async fn transcript_page_candidates(
        &self,
        key: &SessionKey,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<(Option<u64>, HistoryItemPayload)>, bool, bool), ServiceError> {
        self.read_transcript_window(key, before, limit, true).await
    }

    /// Small attach preview. Unlike an actual page it never expands to whole turns.
    ///
    /// # Errors
    /// Returns a store error if the session graph cannot be read.
    pub async fn transcript_preview(
        &self,
        key: &SessionKey,
        limit: usize,
    ) -> Result<Vec<HistoryItemPayload>, ServiceError> {
        let (rows, _, _) = self.read_transcript_window(key, None, limit, false).await?;
        Ok(rows.into_iter().map(|(_, item)| item).collect())
    }

    async fn read_transcript_window(
        &self,
        key: &SessionKey,
        before: Option<u64>,
        limit: usize,
        whole_turns: bool,
    ) -> Result<(Vec<(Option<u64>, HistoryItemPayload)>, bool, bool), ServiceError> {
        let (mut index, gap) = self.transcript_index_until(key, u64::MAX).await?;
        index.sort_by_key(|row| row.group);
        let known = before.is_none() || index.iter().any(|row| row.turn == before);
        let mut newest = Vec::new();
        let mut boundary = None;
        let mut has_witness = false;
        for row in index
            .into_iter()
            .rev()
            .filter(|row| before.is_none() || row.group < before)
        {
            let mut items = self
                .history_node(row.id, row.turn)
                .await?
                .into_iter()
                .enumerate()
                .filter_map(|(part, value)| {
                    project_item(row.id, part, value, |n| self.public_turn_id(key, n))
                        .map(|item| (row.group, item))
                })
                .rev();
            if !whole_turns {
                newest.extend(items.take(limit.saturating_sub(newest.len())));
                if newest.len() >= limit {
                    break;
                }
                continue;
            }
            if boundary.is_some_and(|cut| cut != row.group) {
                if let Some(older) = items.next() {
                    has_witness = true;
                    newest.push(older);
                    break;
                }
            } else {
                newest.extend(items);
                if newest.len() >= limit {
                    boundary = Some(row.group);
                }
            }
        }
        newest.reverse();
        Ok((newest, known, gap && !has_witness))
    }
}

fn project_item(
    node: NodeId,
    part: usize,
    value: ReplayRow,
    name: impl FnOnce(u64) -> Option<norte_code_core::session_stats::PublicTurnId>,
) -> Option<HistoryItemPayload> {
    let (turn, role, kind, text, timestamp, origin, call_id) = value;
    if matches!(role, MessageRole::System | MessageRole::Developer) {
        return None;
    }
    Some(HistoryItemPayload {
        id: Some(format!("{node}:{part}")),
        turn_id: turn.and_then(name).map(|id| id.to_string()),
        role: Some(role),
        kind: Some(kind.history_item(role)),
        content: HistoryContentPayload::Text(text),
        timestamp,
        origin,
        call_id,
        ..Default::default()
    })
}
