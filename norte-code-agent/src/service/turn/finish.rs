//! Terminal publication owns the single transition from execution to a client-visible result.
use super::context::TurnContext;
use crate::service::{Service, mapping::emit};
use norte_code_wire::{ServerEvent, ServerEventKind};

impl Service {
    /// The epilogue every turn exit shares: settle the stats, store them,
    /// set the session phase and emit `TurnFinished`. Returns false when
    /// the client stopped reading.
    ///
    /// The phase is the only thing exits disagree on (a parked turn keeps
    /// its phase, a settled one goes `Idle`), so it travels as a parameter
    /// instead of living in each call site.
    pub(super) async fn finish_turn(
        &self,
        ctx: &mut TurnContext<'_>,
        phase: norte_code_wire::Phase,
        committed: bool,
    ) -> bool {
        let Some(publication) = self.turns.publish(ctx.key, ctx.stats.turn) else {
            return false;
        };
        let _ = self.settle(ctx).await;
        self.store_stats(ctx.key, ctx.stats).await;
        if let Err(error) = self.record_turn_boundary(ctx.key, ctx.stats.turn).await {
            tracing::warn!(session = %ctx.key, %error, "could not persist turn history boundary");
        }
        self.set_phase(ctx.key, phase).await;
        emit(
            ctx.tx,
            ServerEvent::new(
                ctx.request_id,
                Some(ctx.key.clone()),
                ServerEventKind::TurnFinished(norte_code_wire::TurnFinished {
                    cancelled: publication.cancelled,
                    turn: ctx.stats.turn,
                    phase,
                    committed,
                    output_schema_valid: ctx.output_schema_valid,
                }),
            ),
        )
        .await
    }
}
