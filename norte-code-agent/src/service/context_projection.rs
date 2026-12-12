//! Session-bound preparation and activation. Only the host receives these
//! methods: extensions use the narrower invocation port.
use super::Service;
use crate::runtime::request_projection::{LiveProjection, editable};
use norte::{Digest, NodeId};
use norte_code_core::context_projection::ActiveProjection;
use norte_code_plugin_api::{
    ExtensionError as E,
    context_projection::{ProjectionProposal, ScopedContextSnapshot},
};
use norte_code_wire::{
    HistoryContentPayload, HistoryItemKind, HistoryWindowOutcome as Outcome,
    HistoryWindowRequest as Window, HistoryWindowVersion, PluginId, SessionKey,
    context_projection::{ContextPartId, ContextRevision},
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use uuid::Uuid;

impl Service {
    /// Snapshot of visible request inputs, under a host-held logical session and
    /// owner. Both `ReadHistory` and `ReadContext` must be checked around this call.
    /// No request, system prompts or provider envelopes are returned.
    ///
    /// # Errors
    /// Reports an unavailable, moving or oversized snapshot rather than
    /// returning an ambiguous or partial source.
    pub async fn context_snapshot(
        &self,
        key: &SessionKey,
        owner: &PluginId,
        epoch: Uuid,
    ) -> Result<ScopedContextSnapshot, E> {
        let (graph, active_revision) = self
            .sessions
            .read(key, |r| {
                (
                    r.id(),
                    r.durable
                        .active_projection
                        .as_ref()
                        .map_or(0, |p| p.revision),
                )
            })
            .ok_or(E::Unavailable)?;
        let config = self.configuration_revision();
        let session = self.store.load(graph).await.map_err(|_| E::Unavailable)?;
        let head = session.head.ok_or(E::Unavailable)?;
        let ids = self
            .store
            .ancestors(head)
            .await
            .map_err(|_| E::Unavailable)?;
        if ids.len() > ScopedContextSnapshot::MAX_ITEMS {
            return Err(E::TooLarge);
        }
        let by_node: HashMap<String, NodeId> =
            ids.into_iter().map(|n| (n.to_string(), n)).collect();
        let pages = self.visible_context_pages(key).await?;
        let mut items = Vec::new();
        let mut slots = BTreeMap::new();
        let mut bytes = 0usize;
        for item in pages.into_iter().rev().flatten() {
            let Some((address, position)) = item.id.as_deref().and_then(|id| id.rsplit_once(':'))
            else {
                continue;
            };
            let Some(node) = by_node.get(address).copied() else {
                continue;
            };
            match item.kind {
                Some(HistoryItemKind::ToolResult) => {
                    // A single top-level part has public ordinal zero AND raw
                    // ordinal zero. Never infer offsets for a mixed message.
                    if position != "0" {
                        continue;
                    }
                    if !self
                        .editable_context_result(node, item.call_id.as_deref())
                        .await?
                    {
                        continue;
                    }
                    slots.insert(
                        item.id.clone().ok_or(E::Invalid)?,
                        ContextPartId { node, part: 0 },
                    );
                }
                Some(
                    HistoryItemKind::ToolCall | HistoryItemKind::User | HistoryItemKind::Assistant,
                ) => {}
                _ => continue,
            }
            let HistoryContentPayload::Text(text) = &item.content else {
                continue;
            };
            bytes = bytes.checked_add(text.len()).ok_or(E::TooLarge)?;
            if bytes > ScopedContextSnapshot::MAX_VISIBLE_BYTES {
                return Err(E::TooLarge);
            }
            items.push(item);
        }
        // No stale source is promoted by concurrent config/graph change.
        if self.configuration_revision() != config
            || self
                .sessions
                .read(key, super::session_index::SessionRecord::id)
                != Some(graph)
            || self
                .store
                .load(graph)
                .await
                .map_err(|_| E::Unavailable)?
                .head
                != Some(head)
        {
            return Err(E::Unavailable);
        }
        let source = serde_json::to_vec(&(key, owner, epoch, config, graph, head))
            .map_err(|_| E::Invalid)?;
        Ok(ScopedContextSnapshot {
            source: ContextRevision(Digest::of(&source)),
            active_revision,
            items,
            editable: slots,
        })
    }

    async fn editable_context_result(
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
        if message.role != norte::Role::Tool || message.origin.is_some() {
            return Ok(false);
        }
        let [part] = message.parts.as_slice() else {
            return Ok(false);
        };
        Ok(editable(part).is_some_and(|(call, _)| call_id == Some(call.to_string().as_str())))
    }

    async fn visible_context_pages(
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

    /// Promote an inert proposal to the selected request strategy. Source,
    /// compare revision and allowed slots are rechecked under the same
    /// admission/writer that orders prompt and branch updates.
    ///
    /// # Errors
    /// Conflicts, a lost grant or storage failure do not publish a new checkpoint.
    pub async fn activate_context<G: Send + Sync + 'static>(
        self: &Arc<Self>,
        key: &SessionKey,
        owner: &PluginId,
        epoch: Uuid,
        p: ProjectionProposal,
        authorize: impl FnOnce() -> Result<G, E> + Send,
        still_current: Arc<dyn Fn() -> Option<G> + Send + Sync>,
    ) -> Result<u64, E> {
        let admission = self.turns.try_admit(key).map_err(|_| E::Unavailable)?;
        self.recover_pending_terminal(key)
            .await
            .map_err(|_| E::Unavailable)?;
        let writer = self
            .sessions
            .writer(key)
            .await
            .map_err(|_| E::Unavailable)?;
        let snapshot = self.context_snapshot(key, owner, epoch).await?;
        if p.expected_active != snapshot.active_revision || p.source != snapshot.source {
            return Err(E::Conflict {
                current: snapshot.active_revision,
            });
        }
        if p.edits
            .as_slice()
            .iter()
            .any(|e| !snapshot.editable.values().any(|v| *v == e.target))
        {
            return Err(E::Invalid);
        }
        let mut stored = self
            .sessions
            .read(key, |r| {
                Self::stored_session(r, key, self.workspace_root.display().to_string())
            })
            .ok_or(E::Unavailable)?;
        let graph = self
            .store
            .load(stored.norte)
            .await
            .map_err(|_| E::Unavailable)?;
        if graph.phase != crate::runtime::Phase::Idle {
            return Err(E::Unavailable);
        }
        let revision = p.expected_active.checked_add(1).ok_or(E::TooLarge)?;
        let checkpoint = ActiveProjection {
            revision,
            owner: owner.clone(),
            graph: graph.id,
            head: graph.head.ok_or(E::Unavailable)?,
            edits: p.edits,
        };
        stored
            .stats
            .as_mut()
            .ok_or(E::Unavailable)?
            .active_projection = Some(checkpoint.clone());
        let permit = authorize()?;
        let service = self.clone();
        let key = key.clone();
        tokio::spawn(async move {
            let _guards = (writer, admission, permit);
            service
                .directory
                .save_session(&stored)
                .await
                .map_err(|_| E::Unavailable)?;
            service
                .sessions
                .edit(&key, |r| {
                    r.durable.active_projection = Some(checkpoint);
                    r.live.projection_grant = Some(LiveProjection::new(still_current));
                })
                .ok_or(E::Unavailable)?;
            Ok(revision)
        })
        .await
        .map_err(|_| E::Unavailable)?
    }
}
