//! Private provenance of a compaction seed. Unlike session metadata or Message parts,
//! node metadata is not in a portable Conversation. Each seed atomically seals its
//! own last node; imports build fresh nodes and cannot introduce this record.
use crate::runtime::Node;
use norte::{NodeId, SessionId};
use norte_code_wire::SessionKey;
use serde::{Deserialize, Serialize};

const KEY: &str = "norte_code.compaction_boundary.v1";

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Segment {
    pub graph: SessionId,
    pub head: Option<NodeId>,
    pub compacted_from: Option<SessionId>,
    pub seeded: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SeedAnchor {
    pub owner: SessionKey,
    pub destination: SessionId,
    pub previous: Segment,
    /// In-flight turn spanning the cut, never authority for admission or cancellation.
    pub open_turn: Option<u64>,
}

impl SeedAnchor {
    pub(super) fn seal(self, last: &mut Node) -> norte::Result<()> {
        let value = serde_json::to_value(self)
            .map_err(|e| norte::Error::InvalidInput(format!("invalid compaction anchor: {e}")))?;
        last.metadata.insert(KEY.into(), value);
        Ok(())
    }

    pub(crate) fn read(node: &Node) -> Result<Option<Self>, serde_json::Error> {
        node.metadata
            .get(KEY)
            .cloned()
            .map(serde_json::from_value)
            .transpose()
    }
}
