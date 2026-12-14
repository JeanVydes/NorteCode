//! A request-local generic strategy; no callbacks receive the raw request or engine.
use super::{LiveProjection, materialize};
use crate::runtime::{Harness, Session};
use futures_util::future::BoxFuture;
use norte::{Message, NodeId, Role, SessionId};
use norte_code_wire::context_projection::ProjectionEdits;
use std::sync::{Arc, Mutex, PoisonError};

type Plan = Arc<
    dyn Fn(SessionId, NodeId, Option<u64>) -> BoxFuture<'static, Option<ProjectionEdits>>
        + Send
        + Sync,
>;
type Candidate = Option<(NodeId, ProjectionEdits)>;
#[derive(Clone)]
pub(crate) struct AutomaticProjection {
    eager: bool,
    grant: LiveProjection,
    plan: Plan,
    // At idle, freeze the first disposition for the turn, not every continuation.
    cached: Arc<Mutex<Option<(u64, Candidate)>>>,
}
impl AutomaticProjection {
    pub(crate) fn new(eager: bool, grant: LiveProjection, plan: Plan) -> Self {
        Self {
            eager,
            grant,
            plan,
            cached: Arc::default(),
        }
    }
    pub(super) async fn apply(
        &self,
        h: &Harness,
        s: &Session,
        head: NodeId,
        history: &mut [Message],
    ) -> norte::Result<Option<LiveProjection>> {
        if !self.grant.active() {
            return Ok(None);
        }
        let cached = (!self.eager)
            .then(|| {
                self.cached
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
            })
            .flatten()
            .filter(|(turn, _)| *turn == s.turn);
        let candidate = if let Some((_, candidate)) = cached {
            candidate
        } else {
            if !self.eager && !history.last().is_some_and(|m| m.role == Role::User) {
                return Ok(None);
            }
            let reported = history
                .iter()
                .rev()
                .find_map(|m| m.origin.as_ref())
                .and_then(|o| o.usage.input_tokens?.checked_add(o.usage.output_tokens?));
            let candidate = (self.plan)(s.id, head, reported)
                .await
                .map(|edits| (head, edits));
            if !self.eager {
                *self.cached.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some((s.turn, candidate.clone()));
            }
            candidate
        };
        let Some((source, edits)) = candidate else {
            return Ok(None);
        };
        let ids = h.store.ancestors(head).await?;
        if self.grant.active() && materialize(&ids, history, source, &edits) {
            Ok(Some(self.grant.clone()))
        } else {
            Ok(None)
        }
    }
}
