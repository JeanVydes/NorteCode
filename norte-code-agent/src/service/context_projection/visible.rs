//! Bounded visible history and proven editable slots, shared by preparation and activation.
use super::{E, Service, SessionKey};
use crate::runtime::request_projection::editable_result;
use norte::NodeId;
use norte_code_wire::{
    HistoryWindowOutcome as Outcome, HistoryWindowRequest as Window, HistoryWindowVersion,
};
impl Service {
    pub(super) async fn editable_context_result(
        &self,
        node: NodeId,
        call_id: Option<&str>,
    ) -> Result<bool, E> {
        let message = self
            .store
            .node(node)
            .await
            .map_err(|_| E::Unavailable)?
            .message;
        Ok(editable_result(&message)
            .is_some_and(|(call, _)| call_id == Some(call.to_string().as_str())))
    }

    pub(super) async fn visible_context_pages(
        &self,
        key: &SessionKey,
    ) -> Result<Vec<Vec<norte_code_wire::HistoryItemPayload>>, E> {
        // The public item reader already enforces lineage, content shape and
        // visibility. Do not read older graphs as if they were request input.
        let mut cursor = None;
        let mut pages = Vec::new();
        for _ in 0..4 {
            let reply = self
                .transcript_window(
                    key,
                    Window {
                        pagination: HistoryWindowVersion::ItemsV2,
                        include_rewound: false,
                        cursor: cursor.take(),
                        limit: 32,
                    },
                )
                .await
                .map_err(|_| E::Unavailable)?;
            match reply.outcome {
                Outcome::Page { items, next } => {
                    pages.push(items);
                    cursor = next;
                    if cursor.is_none() {
                        break;
                    }
                }
                Outcome::ItemTooLarge => return Err(E::TooLarge),
                _ => return Err(E::Unavailable),
            }
        }
        if cursor.is_some() {
            return Err(E::TooLarge);
        }
        Ok(pages)
    }
}
