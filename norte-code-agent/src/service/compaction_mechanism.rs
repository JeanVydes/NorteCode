//! The compaction mechanism: the layer that stops a request at the threshold,
//! the gate that says when, and the context measurements it uses.
//!
//! It is the engine-side half of compaction. What a compaction does to a
//! session - summarise, seed a fresh one, move the record - belongs to the
//! repository; this is what runs inside every turn's engine.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use norte::{
    Continuation, Layer, LayerContext, Message, ModelRequest, ModelStream, Role, ShortCircuitReason,
};

use crate::runtime::EngineEvent;

/// The marker the compaction layer puts on the error that stops a request.
pub(super) const COMPACTION_SAFE_POINT: &str = "norte-code: compaction safe point";

/// Whether the next request is over the compaction threshold.
///
/// The service updates it from the provider-reported usage as each request is
/// settled; the layer reads it just before the next request. It is shared by
/// every engine built for the turn and dropped after an eager compaction.
pub(super) struct CompactionGate {
    max_context: u64,
    threshold: f64,
    keep_recent: usize,
    due: AtomicBool,
}

impl CompactionGate {
    pub(super) fn new(max_context: u64, threshold: f64, keep_recent: usize) -> Self {
        Self {
            max_context,
            threshold,
            keep_recent,
            due: AtomicBool::new(false),
        }
    }

    /// Records whether the context the next request would carry is over the threshold.
    #[allow(clippy::cast_precision_loss)]
    pub(super) fn update(&self, used: u64) {
        let due = used as f64 >= self.max_context as f64 * self.threshold;
        self.due.store(due, Ordering::Relaxed);
    }

    pub(super) fn due(&self) -> bool {
        self.due.load(Ordering::Relaxed)
    }
}

/// Aborts a model request at a safe point instead of sending it, so the
/// service can compact the idle session and restart the turn on the new one.
pub(super) struct CompactionLayer {
    pub(super) gate: Arc<CompactionGate>,
}

#[async_trait]
impl Layer for CompactionLayer {
    fn name(&self) -> &'static str {
        "compaction"
    }

    async fn wrap(
        &self,
        context: &LayerContext,
        request: ModelRequest,
        next: &dyn Continuation,
    ) -> norte::Result<ModelStream> {
        if self.gate.due() && request.messages.len() > self.gate.keep_recent.saturating_add(1) {
            let detail = format!(
                "used context reached the {} threshold of the model window; \
                 compacting before the next request",
                self.gate.threshold
            );
            // The layer names the refusal; the harness puts it in the audit
            // trail as `LayerShortCircuited` before propagating this.
            return Err(norte::Error::ShortCircuited {
                layer: self.name().to_owned(),
                reason: ShortCircuitReason::Custom {
                    name: "compaction_due".to_owned(),
                    detail: format!("{COMPACTION_SAFE_POINT}: {detail}"),
                },
            });
        }
        next.call(context, request).await
    }
}

pub(super) fn is_compaction_message(message: &str) -> bool {
    message.contains(COMPACTION_SAFE_POINT)
}

/// Whether an engine error is the compaction layer stopping before a request.
pub(super) fn is_compaction_abort(event: &EngineEvent) -> bool {
    matches!(
        event,
        EngineEvent::Error { message, .. } if is_compaction_message(message)
    )
}

/// The context a session currently occupies, in tokens.
///
/// The provider's last prompt count plus its answer is authoritative. Only when
/// no request reported usage do we fall back to a bytes/4 estimate.
pub(super) fn used_context(history: &[Message]) -> u64 {
    if let Some(used) = history
        .iter()
        .rev()
        .find_map(|message| message.origin.as_ref())
        .map(|origin| {
            origin
                .usage
                .input_tokens
                .unwrap_or(0)
                .saturating_add(origin.usage.output_tokens.unwrap_or(0))
        })
        .filter(|used| *used > 0)
    {
        return used;
    }
    estimate_context(history)
}

/// Estimates a history that has not yet been sent to the active model.
pub(super) fn estimate_context(history: &[Message]) -> u64 {
    serde_json::to_vec(history).map_or(0, |bytes| bytes.len() as u64 / 4)
}

/// Where a verbatim suffix may start without orphaning tool results.
pub(super) fn recent_start<T>(messages: &[T], keep: usize, role: impl Fn(&T) -> Role) -> usize {
    let mut start = messages.len().saturating_sub(keep);
    while start > 0
        && messages
            .get(start)
            .is_some_and(|message| role(message) == Role::Tool)
    {
        start = start.saturating_sub(1);
    }
    start
}

/// The positions in `chain` (root first) of the messages of the pinned turns.
///
/// Every boundary names the last message of its turn; the messages of a
/// pinned turn are everything after the previous boundary of the same
/// session, up to that turn's own boundary. A boundary from another session
/// (a compaction ancestor) is skipped, as is one whose head is not in the
/// chain.
pub(super) fn pinned_turn_indices(
    chain: &[norte::NodeId],
    boundaries: &[super::session_record::TurnBoundary],
    pinned: &[u64],
    session: norte::SessionId,
) -> Vec<usize> {
    let mut marks: Vec<(usize, u64)> = boundaries
        .iter()
        .filter(|boundary| boundary.session == session)
        .filter_map(|boundary| {
            let head = boundary.head?;
            chain
                .iter()
                .position(|id| *id == head)
                .map(|position| (position, boundary.turn))
        })
        .collect();
    marks.sort_by_key(|(position, _)| *position);
    let mut indices = Vec::new();
    let mut start = 0_usize;
    for (end, turn) in marks {
        if pinned.contains(&turn) {
            indices.extend(start..=end);
        }
        start = end.saturating_add(1);
    }
    indices
}
