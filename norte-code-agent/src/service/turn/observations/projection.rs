//! Project the existing runner events into a bounded reader, never a new
//! stream or a second lifecycle. Arguments, progress and results stay private.
use super::{TurnFact, TurnReadError, Window};
use norte_code_wire::{Delta, ServerEventKind as Kind};

impl Window {
    pub(in crate::service) fn record(&self, kind: Kind) {
        let fact = match kind {
            Kind::TurnStarted(start) => TurnFact::Started(start.turn),
            Kind::TurnPhase(phase) => TurnFact::Phase(phase.phase),
            Kind::ToolStarted(start) if self.tool_status => {
                let Ok(call) = start.call_id.parse() else {
                    return self.interrupt();
                };
                TurnFact::ToolStarted(call)
            }
            Kind::ToolFinished(end) if self.tool_status && !end.detached => {
                let Ok(call) = end.call_id.parse() else {
                    return self.interrupt();
                };
                TurnFact::ToolSettled {
                    call,
                    is_error: end.is_error,
                }
            }
            Kind::ToolOutput(_) if self.tool_status => return,
            Kind::Delta(delta) => match delta.delta {
                // Only the immutable assistant node proves the final output.
                Delta::Text { .. } | Delta::Refusal { .. } | Delta::Reasoning { .. } => return,
                Delta::ToolArguments { .. } if self.tool_status => return,
                Delta::ToolArguments { .. } | Delta::Media { .. } => return self.interrupt(),
            },
            // These are not execution output. In particular, replay rows never become new text.
            Kind::Committed(_)
            | Kind::RequestReconstructed(_)
            | Kind::MessageReplayed(_)
            | Kind::CompactionStarted(_)
            | Kind::CompactionFinished(_)
            | Kind::SessionStats(_)
            | Kind::RetryScheduled(_)
            | Kind::RetryStarted(_)
            | Kind::Error(_) => return,
            _ => return self.interrupt(),
        };
        self.state.send_if_modified(|prefix| {
            if prefix.ended() {
                return false;
            }
            prefix.append(fact);
            true
        });
    }

    pub(in crate::service) fn interrupt(&self) {
        self.state.send_if_modified(|prefix| {
            if prefix.ended() {
                return false;
            }
            prefix.failure = Some(TurnReadError::Indeterminate);
            true
        });
    }

    // Staging does not wake readers. The original admission releases this result.
    pub(in crate::service) fn stage(&self, kind: Kind) {
        let Kind::TurnFinished(end) = kind else {
            return self.interrupt();
        };
        if !end.phase.is_idle() {
            return self.interrupt();
        }
        self.state.send_if_modified(|prefix| {
            if !prefix.ended() {
                prefix.staged = Some(TurnFact::Finished {
                    phase: end.phase,
                    committed: end.committed,
                    cancelled: end.cancelled,
                    error: end.error,
                    policy_stopped: end.policy_stop.is_some(),
                    output_schema_valid: end.output_schema_valid,
                });
            }
            false
        });
    }

    pub(in crate::service) fn release(&self) {
        self.state.send_if_modified(|prefix| {
            if prefix.ended() {
                return false;
            }
            if let Some(end) = prefix.staged.take() {
                prefix.append(end);
            } else {
                prefix.failure = Some(TurnReadError::Indeterminate);
            }
            true
        });
    }
}
