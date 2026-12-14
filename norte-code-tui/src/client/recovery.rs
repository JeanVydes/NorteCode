//! Hold a requested history refresh until its owning turn is known to be idle.
use norte_code_client::DecodedEvent;
use norte_code_wire::PublicTurnId;
use norte_code_wire::{ErrorCode, ServerEventKind as Kind, TurnPhaseName};

#[derive(Default)]
enum Activity {
    #[default]
    Idle,
    Running(Option<PublicTurnId>),
}

#[derive(Default)]
pub(super) struct StreamRecovery {
    activity: Activity,
    history_needed: bool,
}
impl StreamRecovery {
    pub(super) fn observe(&mut self, event: &DecodedEvent) -> bool {
        match &event.kind {
            Kind::AttachmentState(snapshot) if !snapshot.revoked => {
                self.activity = snapshot
                    .active_turn
                    .as_ref()
                    .map_or(Activity::Idle, |turn| {
                        Activity::Running(PublicTurnId::new(&turn.turn_id).ok())
                    });
            }
            Kind::InputAccepted(input) if !input.queued => {
                self.activity = Activity::Running(PublicTurnId::new(&input.turn_id).ok());
            }
            Kind::TurnPhase(phase) if phase.phase != TurnPhaseName::Queued => {
                self.activity = Activity::Running(event.turn_id.clone());
            }
            Kind::TurnStarted(_) => self.activity = Activity::Running(event.turn_id.clone()),
            Kind::TurnFinished(_) | Kind::TurnStopped(_) => {
                if !matches!((&self.activity, &event.turn_id), (Activity::Running(Some(active)),Some(incoming)) if active != incoming)
                {
                    self.activity = Activity::Idle;
                }
            }
            Kind::Error(error) if error.code == ErrorCode::ReplayUnavailable => {
                self.history_needed = true;
            }
            _ => {}
        }
        matches!(self.activity, Activity::Idle) && std::mem::take(&mut self.history_needed)
    }
}
