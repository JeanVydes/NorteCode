//! Bounded item pages over immutable nodes. Ancestry selection is still an ID-only scan.
use super::{IndexedNode, project_item};
use crate::service::{Service, ServiceError};
use norte::{NodeId, SessionId};
use norte_code_wire::{
    HISTORY_PAGE_MAX_ITEMS, HISTORY_WINDOW_BYTES, HistoryWindowCursor as Cursor,
    HistoryWindowOutcome as Outcome, HistoryWindowReply as Reply, HistoryWindowRequest as Request,
    HistoryWindowVersion as Version, SessionKey,
};
use serde::{Deserialize, Serialize};
use std::io::{self, Write};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    pagination: Version,
    key: SessionKey,
    graph: SessionId,
    /// Newer appends cannot become part of this walk.
    head: NodeId,
    /// Do not retroactively label previously unnumbered parts when a turn finishes.
    turn_ceiling: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Position {
    snapshot: Snapshot,
    node: NodeId,
    /// Inclusive index of the next older projected part.
    part: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    frontier: bool,
}

struct ByteCount(usize);
impl Write for ByteCount {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(data.len());
        if self.0 > HISTORY_WINDOW_BYTES {
            return Err(io::Error::other("page limit"));
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Service {
    /// Read one bounded active-graph page. A cursor only selects a position in
    /// the already-authorized session; graph membership is checked before loading nodes.
    ///
    /// # Errors
    /// Returns an error for invalid limits, a missing session, or a storage failure.
    pub async fn transcript_window(
        &self,
        key: &SessionKey,
        request: Request,
    ) -> Result<Reply, ServiceError> {
        let outcome = self.window_outcome(key, request).await?;
        Ok(Reply {
            pagination: Version::ItemsV2,
            outcome,
        })
    }

    async fn window_outcome(
        &self,
        key: &SessionKey,
        request: Request,
    ) -> Result<Outcome, ServiceError> {
        let limit = usize::try_from(request.limit)
            .ok()
            .filter(|_| (1..=HISTORY_PAGE_MAX_ITEMS).contains(&request.limit))
            .ok_or_else(|| {
                ServiceError::History("history item limit must be between 1 and 100".into())
            })?;
        let (graph, latest_turn) = self
            .sessions
            .read(key, |record| {
                (
                    record.id(),
                    record
                        .durable
                        .turn_boundaries
                        .iter()
                        .map(|b| b.turn)
                        .max()
                        .unwrap_or(0),
                )
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        if request.include_rewound {
            return Ok(Outcome::ArchivedHistoryUnsupported);
        }
        let resume = if let Some(cursor) = request.cursor {
            let Some(at) = cursor.decode::<Position>() else {
                return Ok(Outcome::StaleCursor);
            };
            if &at.snapshot.key != key
                || at.snapshot.graph != graph
                || at.snapshot.turn_ceiling > latest_turn
            {
                return Ok(Outcome::StaleCursor);
            }
            Some(at)
        } else {
            None
        };
        let ceiling = resume
            .as_ref()
            .map_or(latest_turn, |at| at.snapshot.turn_ceiling);
        let (mut index, gap) = self.transcript_index_until(key, ceiling).await?;
        if self.require_record(key)?.0 != graph {
            return Ok(Outcome::StaleCursor);
        }
        let (snapshot, first_part) = if let Some(at) = resume {
            let Some(last) = index.iter().rposition(|n| n.id == at.snapshot.head) else {
                return Ok(Outcome::StaleCursor);
            };
            if at.frontier {
                return Ok(if gap && at.node == at.snapshot.head && at.part == 0 {
                    Outcome::EarlierHistoryUnavailable
                } else {
                    Outcome::StaleCursor
                });
            }
            index.truncate(last.saturating_add(1));
            let Some(start) = index.iter().rposition(|n| n.id == at.node) else {
                return Ok(Outcome::StaleCursor);
            };
            index.truncate(start.saturating_add(1));
            (at.snapshot, Some(at.part))
        } else {
            let Some(last) = index.last() else {
                if gap {
                    return Ok(Outcome::EarlierHistoryUnavailable);
                }
                return Ok(Outcome::Page {
                    items: vec![],
                    next: None,
                });
            };
            (
                Snapshot {
                    pagination: Version::ItemsV2,
                    key: key.clone(),
                    graph,
                    head: last.id,
                    turn_ceiling: ceiling,
                },
                None,
            )
        };
        self.project_window(index, snapshot, first_part, limit, gap)
            .await
    }

    async fn project_window(
        &self,
        index: Vec<IndexedNode>,
        snapshot: Snapshot,
        mut first_part: Option<usize>,
        limit: usize,
        gap: bool,
    ) -> Result<Outcome, ServiceError> {
        // Reserve cursor maximum plus fixed JSON wrapper/syntax. The limit applies
        // to the complete page payload, not to transport headers or stored nodes.
        let mut left = HISTORY_WINDOW_BYTES.saturating_sub(Cursor::MAX_BYTES + 128);
        let mut items = Vec::new();
        for row in index.into_iter().rev() {
            let mut parts = self.history_node(row.id, row.turn).await?;
            if let Some(at) = first_part.take() {
                if at >= parts.len()
                    || parts.get(at).is_some_and(|p| {
                        matches!(
                            p.1,
                            norte_code_wire::MessageRole::System
                                | norte_code_wire::MessageRole::Developer
                        )
                    })
                {
                    return Ok(Outcome::StaleCursor);
                }
                parts.truncate(at.saturating_add(1));
            }
            for (part, value) in parts.into_iter().enumerate().rev() {
                let Some(item) = project_item(row.id, part, value, |n| {
                    self.public_turn_id(&snapshot.key, n)
                }) else {
                    continue;
                };
                let mut size = ByteCount(1); // comma between serialized items
                if items.len() >= limit
                    || serde_json::to_writer(&mut size, &item).is_err()
                    || size.0 > left
                {
                    if items.is_empty() {
                        return Ok(Outcome::ItemTooLarge);
                    }
                    let Some(next) = Cursor::encode(&Position {
                        snapshot,
                        node: row.id,
                        part,
                        frontier: false,
                    }) else {
                        return Ok(Outcome::ItemTooLarge);
                    };
                    items.reverse();
                    return Ok(Outcome::Page {
                        items,
                        next: Some(next),
                    });
                }
                left = left.saturating_sub(size.0);
                items.push(item);
            }
        }
        items.reverse();
        let next = if gap {
            if items.is_empty() {
                return Ok(Outcome::EarlierHistoryUnavailable);
            }
            Some(
                Cursor::encode(&Position {
                    node: snapshot.head,
                    part: 0,
                    snapshot,
                    frontier: true,
                })
                .ok_or_else(|| ServiceError::History("cannot encode compaction frontier".into()))?,
            )
        } else {
            None
        };
        Ok(Outcome::Page { items, next })
    }
}
