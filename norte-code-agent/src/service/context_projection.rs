//! Session-bound preparation and activation. Only the host receives these
//! methods: extensions use the narrower invocation port.
mod candidate;
mod visible;
use super::Service;
use crate::runtime::request_projection::LiveProjection;
pub(super) use candidate::CandidateSlot;
use norte::{Digest, NodeId};
use norte_code_core::context_projection::ActiveProjection;
use norte_code_plugin_api::{
    ExtensionError as E,
    context_projection::{ProjectionProposal, ScopedContextSnapshot},
};
use norte_code_wire::{
    HistoryContentPayload, HistoryItemKind, PluginId, SessionKey,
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
        let mut by_node = HashMap::<String, NodeId>::new();
        let mut cursor = Some(head);
        while let Some(node) = cursor {
            if by_node.len() >= ScopedContextSnapshot::MAX_ITEMS {
                return Err(E::TooLarge);
            }
            if by_node.insert(node.to_string(), node).is_some() {
                return Err(E::Invalid);
            }
            cursor = self
                .store
                .node(node)
                .await
                .map_err(|_| E::Unavailable)?
                .parent;
        }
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
        let source = source_revision(key, owner, epoch, config, graph, head)?;
        Ok(ScopedContextSnapshot {
            source,
            active_revision,
            items,
            editable: slots,
        })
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
        let snapshot = self.context_snapshot(key, owner, epoch).await?;
        let checked = validate(p, &snapshot, None)?;
        self.commit_validated(key, owner, epoch, checked, authorize, still_current)
            .await
    }

    async fn commit_validated<G: Send + Sync + 'static>(
        self: &Arc<Self>,
        key: &SessionKey,
        owner: &PluginId,
        epoch: Uuid,
        checked: Validated,
        authorize: impl FnOnce() -> Result<G, E> + Send,
        still_current: Arc<dyn Fn() -> Option<G> + Send + Sync>,
    ) -> Result<u64, E> {
        let Validated {
            proposal: p,
            expires,
        } = checked;
        let admission = self.turns.try_admit(key).map_err(|_| E::Unavailable)?;
        self.recover_pending_terminal(key)
            .await
            .map_err(|_| E::Unavailable)?;
        let writer = self
            .sessions
            .writer(key)
            .await
            .map_err(|_| E::Unavailable)?;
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
        // Only the short revision comparisons and durable publication require exclusive admission.
        let revision_now = stored
            .stats
            .as_ref()
            .and_then(|s| s.active_projection.as_ref())
            .map_or(0, |a| a.revision);
        if revision_now != p.expected_active
            || source_revision(
                key,
                owner,
                epoch,
                self.configuration_revision(),
                graph.id,
                graph.head.ok_or(E::Unavailable)?,
            )? != p.source
        {
            return Err(E::Conflict {
                current: revision_now,
            });
        }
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
        if expires.is_some_and(|limit| std::time::Instant::now() >= limit) {
            return Err(E::Revoked);
        }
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

/// Runtime-private proof of validation against an immutable exact source. Never public or persisted.
#[derive(Debug)]
struct Validated {
    proposal: ProjectionProposal,
    expires: Option<std::time::Instant>,
}
fn validate(
    p: ProjectionProposal,
    snapshot: &ScopedContextSnapshot,
    expires: Option<std::time::Instant>,
) -> Result<Validated, E> {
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
    Ok(Validated {
        proposal: p,
        expires,
    })
}

fn source_revision(
    key: &SessionKey,
    owner: &PluginId,
    epoch: Uuid,
    config: u64,
    graph: norte::SessionId,
    head: NodeId,
) -> Result<ContextRevision, E> {
    let source =
        serde_json::to_vec(&(key, owner, epoch, config, graph, head)).map_err(|_| E::Invalid)?;
    Ok(ContextRevision(Digest::of(&source)))
}
