//! Stateless projection of an already admitted conversation, not a lifecycle owner.
use self::raep_types::{
    ContentPart, ErrorCode, Event, ExecutionId, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, MessageEvent, MessageId, Observed, PartAdded,
    StandardErrorCode,
};
use norte::id::NodeId;
use norte_code_agent::service::TurnFact;
use norte_code_wire::ErrorCode as HostError;
use raep_ports::RuntimeError;
use raep_types_v2 as raep_types;

mod tool;

fn message_id(node: NodeId) -> Result<MessageId, RuntimeError> {
    MessageId::new(node.to_string()).map_err(|_| RuntimeError::InvalidIdentifier)
}

fn failure(code: StandardErrorCode, message: &'static str) -> ExecutionOutcome {
    ExecutionOutcome::Failed {
        code: ErrorCode::Standard(code),
        message: message.into(),
        retryable: false,
    }
}

fn category(error: HostError) -> StandardErrorCode {
    match error {
        HostError::InvalidRequest => StandardErrorCode::MalformedRequest,
        HostError::NotFound => StandardErrorCode::NotFound,
        HostError::Conflict => StandardErrorCode::Conflict,
        HostError::Capability | HostError::Unsupported => StandardErrorCode::Unsupported,
        HostError::Provider | HostError::Internal => StandardErrorCode::BackendFailure,
        HostError::ReplayUnavailable => StandardErrorCode::ReplayUnavailable,
    }
}

fn unknown() -> RuntimeError {
    RuntimeError::OutcomeUnknown {
        message: "Execution requires host reconciliation".into(),
    }
}

/// None skips local progress only. Return the actual cursor of the next emitted fact.
/// The caller must keep the UTF-8 bound fixed for a run and enforce the negotiated
/// encoded frame limit separately, including escaping and envelope overhead.
/// A rejected part stops the observation; never skip it, split it or advance its cursor.
pub(super) fn project(
    execution: &ExecutionId,
    fact: TurnFact,
    max_text_bytes: usize,
) -> Result<Option<Event>, RuntimeError> {
    let lifecycle = |state| {
        Event::Execution(ExecutionObservationPayload {
            execution_id: execution.clone(),
            observation: ExecutionObservation::Lifecycle(state),
        })
    };
    let output = |value| {
        Event::Message(Observed {
            execution: execution.clone(),
            value,
        })
    };
    let event = match fact {
        TurnFact::Started(_) => lifecycle(ExecutionLifecycle::Active),
        TurnFact::Phase(_) => return Ok(None),
        TurnFact::ToolStarted(call) => tool::status(execution, call, None)?,
        TurnFact::ToolSettled { call, is_error } => tool::status(execution, call, Some(is_error))?,
        TurnFact::Opened(node) => output(MessageEvent::Opened(message_id(node)?)),
        TurnFact::Text {
            message,
            index,
            text,
        } => {
            if text.len() > max_text_bytes {
                return Err(RuntimeError::Failed {
                    message: "Committed text exceeds observation limit".into(),
                    retryable: false,
                });
            }
            output(MessageEvent::PartAdded(PartAdded {
                message: message_id(message)?,
                index,
                part: ContentPart::Text(text.into()),
            }))
        }
        TurnFact::Closed(node) => output(MessageEvent::Closed(message_id(node)?)),
        TurnFact::Finished {
            phase,
            committed,
            cancelled,
            error,
            policy_stopped,
            output_schema_valid,
        } => {
            if !phase.is_idle() {
                return Err(unknown());
            }
            // The host clears policy and error on confirmed cancellation.
            // An interrupted assistant may already have a durable partial answer.
            let outcome = if cancelled {
                if error.is_some() || policy_stopped {
                    return Err(unknown());
                }
                ExecutionOutcome::Cancelled
            } else if let Some(error) = error {
                failure(category(error), "Execution failed")
            } else if policy_stopped {
                failure(
                    StandardErrorCode::InvalidPrecondition,
                    "Execution stopped by policy",
                )
            } else if output_schema_valid == Some(false) {
                failure(
                    StandardErrorCode::InvalidPrecondition,
                    "Output validation failed",
                )
            } else if committed {
                ExecutionOutcome::Completed { stop_reason: None }
            } else {
                return Err(unknown());
            };
            lifecycle(ExecutionLifecycle::Settled { outcome })
        }
    };
    Ok(Some(event))
}

#[cfg(test)]
mod tests {
    use super::*;
    use norte_code_wire::{Phase, TurnPhaseName};

    #[test]
    fn only_start_reports_activity_and_progress_has_no_cursor_of_its_own() {
        let execution = ExecutionId::generate();
        let active = project(&execution, TurnFact::Started(42), 0).expect("start");
        assert_eq!(
            active,
            Some(Event::Execution(ExecutionObservationPayload {
                execution_id: execution.clone(),
                observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Active),
            }))
        );
        assert!(ExecutionLifecycle::Admitted.can_transition_to(&ExecutionLifecycle::Active));
        assert_eq!(
            project(&execution, TurnFact::Phase(TurnPhaseName::Retrying), 0),
            Ok(None)
        );
    }

    #[test]
    fn complete_parts_reuse_the_node_id_and_do_not_split_utf8() {
        let execution = ExecutionId::generate();
        let node = NodeId::new();
        let id = MessageId::new(node.into_uuid().to_string()).expect("canonical");
        let text = TurnFact::Text {
            message: node,
            index: 0,
            text: "é".into(),
        };
        for (fact, value) in [
            (TurnFact::Opened(node), MessageEvent::Opened(id.clone())),
            (
                text.clone(),
                MessageEvent::PartAdded(PartAdded {
                    message: id.clone(),
                    index: 0,
                    part: ContentPart::Text("é".into()),
                }),
            ),
            (TurnFact::Closed(node), MessageEvent::Closed(id)),
        ] {
            let expected = Some(Event::Message(Observed {
                execution: execution.clone(),
                value,
            }));
            assert_eq!(
                project(&execution, fact.clone(), 2).expect("event"),
                expected
            );
            assert_eq!(project(&execution, fact, 2).expect("replay"), expected);
        }
        assert!(matches!(
            project(&execution, text, 1),
            Err(RuntimeError::Failed {
                retryable: false,
                ..
            })
        ));
    }

    fn settle(fact: TurnFact) -> Result<ExecutionOutcome, RuntimeError> {
        let Some(Event::Execution(ExecutionObservationPayload {
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled { outcome }),
            ..
        })) = project(&ExecutionId::generate(), fact, 0)?
        else {
            return Err(RuntimeError::Unsupported);
        };
        Ok(outcome)
    }

    #[test]
    fn only_a_clean_idle_commit_completes_and_cancel_can_include_partial_output() {
        let end = |phase, committed, cancelled| TurnFact::Finished {
            phase,
            committed,
            cancelled,
            error: None,
            policy_stopped: false,
            output_schema_valid: None,
        };
        assert_eq!(
            settle(end(Phase::Idle, true, false)),
            Ok(ExecutionOutcome::Completed { stop_reason: None })
        );
        for committed in [false, true] {
            assert_eq!(
                settle(end(Phase::Idle, committed, true)),
                Ok(ExecutionOutcome::Cancelled)
            );
        }
        for invalid in [
            end(Phase::Idle, false, false),
            end(Phase::Running, true, false),
            end(Phase::AwaitingTool, false, true),
        ] {
            assert!(matches!(
                settle(invalid),
                Err(RuntimeError::OutcomeUnknown { .. })
            ));
        }
    }

    #[test]
    fn policy_schema_and_provider_failures_are_sanitized_and_not_retried() {
        for (error, policy_stopped, output_schema_valid, code, message) in [
            (
                Some(HostError::Provider),
                false,
                None,
                StandardErrorCode::BackendFailure,
                "Execution failed",
            ),
            (
                None,
                true,
                None,
                StandardErrorCode::InvalidPrecondition,
                "Execution stopped by policy",
            ),
            (
                None,
                false,
                Some(false),
                StandardErrorCode::InvalidPrecondition,
                "Output validation failed",
            ),
        ] {
            for committed in [false, true] {
                let end = TurnFact::Finished {
                    phase: Phase::Idle,
                    committed,
                    cancelled: false,
                    error,
                    policy_stopped,
                    output_schema_valid,
                };
                assert_eq!(
                    settle(end),
                    Ok(ExecutionOutcome::Failed {
                        code: ErrorCode::Standard(code.clone()),
                        message: message.into(),
                        retryable: false,
                    })
                );
            }
        }
    }
}
