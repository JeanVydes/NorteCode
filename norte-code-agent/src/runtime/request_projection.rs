//! Request-local edits against proven graph coordinates. No plugin IO or policy
//! runs here, and the returned message vector is never a graph mutation.
use norte::{CallId, Message, NodeId, Part, Role};
use norte_code_wire::context_projection::{ContextPartId, ProjectionEdits};

mod automatic;
mod prompt;
pub(crate) use automatic::AutomaticProjection;
pub use prompt::PromptGuidance;

type EffectPermit = Box<dyn Send + Sync>;
type Check = dyn Fn() -> Option<EffectPermit> + Send + Sync;

/// A live authority check is never reconstructed from the stored checkpoint itself.
#[derive(Clone)]
pub(crate) struct LiveProjection(std::sync::Arc<Check>);
impl LiveProjection {
    pub(crate) fn new<G: Send + Sync + 'static>(
        check: std::sync::Arc<dyn Fn() -> Option<G> + Send + Sync>,
    ) -> Self {
        Self(std::sync::Arc::new(move || {
            check().map(|g| Box::new(g) as EffectPermit)
        }))
    }
    pub(crate) fn active(&self) -> bool {
        self.admit().is_ok()
    }
    pub(crate) fn admit(&self) -> norte::error::Result<EffectPermit> {
        (self.0)().ok_or_else(|| {
            norte::Error::InvalidInput("context projection authority retired".into())
        })
    }
}
impl std::fmt::Debug for LiveProjection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveProjection")
    }
}

impl super::Harness {
    pub(crate) fn with_projection(
        mut self,
        p: Option<(
            norte_code_core::context_projection::ActiveProjection,
            LiveProjection,
        )>,
    ) -> Self {
        self.projection = p;
        self
    }
    pub(super) async fn project_history(
        &self,
        session: &super::Session,
        history: &mut [Message],
    ) -> norte::error::Result<Option<LiveProjection>> {
        let Some(head) = session.head else {
            return Ok(None);
        };
        if let Some((p, grant)) = &self.projection
            && session.id == p.graph
            && grant.active()
        {
            let ids = self.store.ancestors(head).await?;
            if grant.active() && materialize(&ids, history, p.head, &p.edits) {
                return Ok(Some(grant.clone()));
            }
        }
        let Some(auto) = self.activation.as_ref().and_then(|a| a.context.as_ref()) else {
            return Ok(None);
        };
        auto.apply(self, session, head, history).await
    }
}

/// A slot is eligible only when it is an ordinary correlated tool observation
/// with one unannotated text body. Do not project failures, structured results,
/// provider-managed envelopes, media, citations or signed continuity.
pub(crate) fn editable(part: &Part) -> Option<(CallId, &str)> {
    let Part::ToolResult(result) = part else {
        return None;
    };
    if result.is_error || result.structured.is_some() {
        return None;
    }
    let [Part::Text(value)] = result.parts.as_slice() else {
        return None;
    };
    (value.citations.is_empty() && value.continuity.is_none())
        .then_some((result.call_id, &value.text))
}

/// Match the exact single-part shape offered by the host. A visible ordinal
/// cannot prove the position of a result in a mixed message.
pub(crate) fn editable_result(row: &Message) -> Option<(CallId, &str)> {
    if row.role != Role::Tool || row.origin.is_some() {
        return None;
    }
    let [part] = row.parts.as_slice() else {
        return None;
    };
    editable(part)
}

fn locate(ids: &[NodeId], rows: &[Message], target: ContextPartId) -> Option<usize> {
    if target.part != 0 {
        return None;
    }
    let i = ids.iter().position(|id| *id == target.node)?;
    let (call, _) = editable_result(rows.get(i)?)?;
    // Require one call anywhere in this request, before the result; a repeated
    // ID after the baseline makes the request ambiguous just as an earlier one does.
    let mut calls = rows
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == Role::Assistant)
        .flat_map(|(n, m)| {
            m.parts
                .iter()
                .filter_map(Part::as_tool_call)
                .map(move |c| (n, c.call_id))
        })
        .filter(|(_, id)| *id == call);
    if calls.next()?.0 >= i || calls.next().is_some() {
        return None;
    }
    let results = rows
        .iter()
        .filter(|m| m.role == Role::Tool)
        .flat_map(|m| &m.parts)
        .filter_map(Part::as_tool_result)
        .filter(|r| r.call_id == call)
        .take(2)
        .count();
    (results == 1).then_some(i)
}

/// The caller supplies the ID ancestry for the *same head* used to load the
/// request messages and a still-authorized checkpoint. Validate the complete
/// set before replacing any text: an invalid target must never partially apply.
pub(crate) fn materialize(
    ids: &[NodeId],
    rows: &mut [Message],
    baseline: NodeId,
    edits: &ProjectionEdits,
) -> bool {
    if ids.len() != rows.len() {
        return false;
    }
    let Some(end) = ids.iter().position(|id| *id == baseline) else {
        return false;
    };
    let mut positions = Vec::with_capacity(edits.as_slice().len());
    for edit in edits.as_slice() {
        let Some(i) = locate(ids, rows, edit.target) else {
            return false;
        };
        if i > end {
            return false;
        }
        positions.push(i);
    }
    for (i, edit) in positions.into_iter().zip(edits.as_slice()) {
        let Some(Part::ToolResult(body)) = rows.get_mut(i).and_then(|m| m.parts.first_mut()) else {
            return false;
        };
        let [Part::Text(text)] = body.parts.as_mut_slice() else {
            return false;
        };
        text.text.clone_from(&edit.replacement);
    }
    true
}

#[cfg(test)]
#[path = "../../tests/unit/runtime/request_projection.rs"]
mod tests;
