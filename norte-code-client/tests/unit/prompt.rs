//! Negative and positive one-shot exchanges using the real RAEP client.
use super::*;
use raep_types_v2::ClientId;

#[path = "prompt/script.rs"]
mod script;
use script::scenario;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cut {
    Prefix,
    Eof,
    Ack,
    TerminalOnly,
    BeforeEvent,
    NoReceipt,
    ChangedStream,
    ReusedConnection,
    ReusedAttachment,
    WrongExecution,
    Shutdown,
    SecondLoss,
    Gap,
    Capacity,
    Protocol,
    Rejected,
    Budget,
}

const INPUT: &str = "  salida\n";

#[derive(Clone, PartialEq, Eq, Debug)]
enum Case {
    Cut(Cut),
    Normal,
    Late,
    Lost,
    Mismatch,
    UnknownRequest,
    Incomplete,
    Cancelled,
    NonText,
    Reject {
        code: StandardErrorCode,
        observed: bool,
    },
    OpenText,
    OpenOther,
    FinalAckFails,
    Failed,
    Observer,
    Gap,
    History,
}

#[derive(Debug, Eq, PartialEq)]
enum Step {
    Accepted,
    Apply(MessageId),
    Ack(u64),
}

#[derive(Default)]
struct Trace {
    steps: std::sync::Arc<std::sync::Mutex<Vec<Step>>>,
    inputs: Vec<Message>,
    acks: Vec<u64>,
    accepted: bool,
    closed: bool,
    ack_failed: bool,
    client: Option<ClientId>,
    attach: Option<AttachRequest>,
}

#[tokio::test]
async fn complete_answer_only_after_correlated_acceptance_even_if_shutdown_fails() {
    for case in [Case::Normal, Case::Late, Case::History, Case::FinalAckFails] {
        let (result, trace) = scenario(case.clone(), INPUT).await;
        assert_eq!(
            result.unwrap().value.content.as_slice(),
            &[ContentPart::Text("Café".into())]
        );
        assert_eq!(trace.inputs.len(), 1);
        assert_eq!(
            trace.inputs[0].content.as_slice(),
            &[ContentPart::Text(INPUT.into())]
        );
        assert!(trace.closed);
        assert_eq!(trace.ack_failed, case == Case::FinalAckFails);
        match case {
            Case::History => assert_eq!(trace.acks, [4, 5, 6, 7, 8]),
            Case::Late => assert_eq!(trace.acks, [4]),
            _ => assert_eq!(trace.acks, [1, 2, 3, 4]),
        }
    }
}

#[tokio::test]
async fn unknown_is_not_permission_to_retry_or_confirm_a_bad_frame() {
    for case in [
        Case::Lost,
        Case::Mismatch,
        Case::UnknownRequest,
        Case::Incomplete,
        Case::NonText,
    ] {
        let (result, trace) = scenario(case.clone(), INPUT).await;
        assert_eq!(result, Err(PromptError::OutcomeUnknown), "{case:?}");
        assert_eq!(trace.inputs.len(), 1);
        match case {
            Case::Incomplete => assert_eq!(trace.acks, [1, 2]),
            Case::NonText => assert_eq!(trace.acks, [1]),
            _ => assert_eq!(trace.acks, [] as [u64; 0]),
        }
    }
}

#[tokio::test]
async fn a_message_alone_does_not_imply_completion() {
    for (case, error) in [
        (Case::Cancelled, PromptError::Cancelled),
        (
            Case::Failed,
            PromptError::Failed(ErrorCode::Standard(StandardErrorCode::BackendFailure)),
        ),
    ] {
        let (result, trace) = scenario(case, INPUT).await;
        assert_eq!(result, Err(error));
        assert_eq!(trace.inputs.len(), 1);
    }
}

#[tokio::test]
async fn no_submission_without_bounded_input_controller_or_contiguous_history() {
    for input in ["  ", &"é".repeat(4097)] {
        let (result, trace) = scenario(Case::Normal, input).await;
        assert_eq!(result, Err(PromptError::Input));
        assert_eq!(trace.inputs, [] as [Message; 0]);
    }
    for case in [Case::Observer, Case::Gap] {
        let (result, trace) = scenario(case, INPUT).await;
        assert_eq!(result, Err(PromptError::Attach));
        assert!(trace.inputs.is_empty() && trace.acks.is_empty());
    }
}

#[tokio::test]
async fn closing_a_historical_message_is_not_a_new_answer() {
    for (case, prefix) in [(Case::OpenText, 3), (Case::OpenOther, 4)] {
        let (result, trace) = scenario(case, INPUT).await;
        assert_eq!(result, Err(PromptError::OutcomeUnknown));
        assert_eq!(trace.inputs.len(), 1);
        assert!(trace.accepted);
        assert_eq!(trace.acks, [prefix]);
    }
}

#[tokio::test]
async fn rejection_after_possible_effect_or_observation_is_ambiguous() {
    use StandardErrorCode as Code;
    for code in [
        Code::Unauthorized,
        Code::Conflict,
        Code::BackendFailure,
        Code::Forbidden,
        Code::NotFound,
        Code::Unsupported,
        Code::Indeterminate,
        Code::Timeout,
        Code::CapabilityRequired,
        Code::InvalidPrecondition,
        Code::ResourceExhausted,
    ] {
        for observed in [false, true] {
            let case = Case::Reject {
                code: code.clone(),
                observed,
            };
            let (result, trace) = scenario(case, INPUT).await;
            let expected = match code {
                Code::CapabilityRequired | Code::InvalidPrecondition | Code::ResourceExhausted
                    if !observed =>
                {
                    PromptError::Rejected(ErrorCode::Standard(code.clone()))
                }
                _ => PromptError::OutcomeUnknown,
            };
            assert_eq!(result, Err(expected), "{code:?}, observed={observed}");
            assert_eq!(trace.inputs.len(), 1);
            assert_eq!(trace.acks, [] as [u64; 0]);
        }
    }
}
