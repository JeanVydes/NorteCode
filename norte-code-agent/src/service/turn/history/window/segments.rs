//! Walk only immutable ranges attested by this logical session's compaction writer.
//! A pre-anchor seed is an explicit frontier, not permission to guess from content.
use crate::runtime::session::compaction::{SeedAnchor, Segment};
use crate::service::{Service, ServiceError};
use norte::{NodeId, SessionId};
use norte_code_wire::SessionKey;
use std::collections::HashSet;

pub(super) struct Nodes {
    pub graph: SessionId,
    pub ids: Vec<NodeId>,
    pub open_turn: Option<u64>,
}

impl Service {
    pub(in crate::service) fn legacy_history_gap() -> ServiceError {
        ServiceError::History(
            "HISTORY_INCOMPLETE: earlier messages predate durable compaction boundaries; only the verified recent history is available".into()
        )
    }

    pub(super) async fn sealed_segments(
        &self,
        key: &SessionKey,
    ) -> Result<(Vec<Nodes>, bool), ServiceError> {
        let mut segment = self
            .sessions
            .read(key, |r| Segment {
                graph: r.id(),
                head: None,
                compacted_from: r.durable.compacted_from,
                seeded: r.durable.compaction_baseline,
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        segment.head = self.store.load(segment.graph).await?.head;
        let mut segments = Vec::new();
        let mut seen = HashSet::new();
        let mut open_turn = None;
        let gap = loop {
            if !seen.insert(segment.graph) {
                return Err(ServiceError::History(
                    "invalid compaction ancestry cycle".into(),
                ));
            }
            let mut ids = if let Some(head) = segment.head {
                self.store.ancestors(head).await?
            } else {
                Vec::new()
            };
            let anchor = if let Some(previous) = segment.compacted_from {
                let Some(end) = segment
                    .seeded
                    .checked_sub(1)
                    .and_then(|i| ids.get(i))
                    .copied()
                else {
                    break true;
                };
                let seal = self.store.node(end).await?;
                let found = SeedAnchor::read(&seal).map_err(|_| {
                    ServiceError::History("malformed private compaction boundary".into())
                })?;
                if let Some(a) = &found
                    && (&a.owner != key
                        || a.destination != segment.graph
                        || a.previous.graph != previous)
                {
                    return Err(ServiceError::History(
                        "compaction boundary does not belong to this session".into(),
                    ));
                }
                ids.drain(..segment.seeded);
                found
            } else {
                None
            };
            segments.push(Nodes {
                graph: segment.graph,
                ids,
                open_turn,
            });
            let Some(anchor) = anchor else {
                break segment.compacted_from.is_some();
            };
            let previous = self.store.load(anchor.previous.graph).await?;
            if previous.head != anchor.previous.head {
                return Err(ServiceError::History(
                    "retired compaction graph has an inconsistent sealed head".into(),
                ));
            }
            segment = anchor.previous;
            open_turn = anchor.open_turn;
        };
        segments.reverse();
        Ok((segments, gap))
    }
}
