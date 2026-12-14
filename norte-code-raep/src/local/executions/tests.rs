use super::*;
use raep_types_v2::{Content, MessageId};

fn message(parts: Vec<ContentPart>) -> Message {
    Message {
        id: MessageId::generate(),
        content: Content::new(parts).expect("nonempty"),
    }
}

#[test]
fn single_part_is_exact_and_bounded_by_utf8_bytes() {
    let input = message(vec![ContentPart::Text(" é ".into())]);
    assert_eq!(text_input(input.clone(), 4), Ok(" é ".into()));
    assert!(text_input(input, 3).is_err());
    assert!(text_input(message(vec![ContentPart::Text(" ".into())]), 4).is_err());
    for parts in [
        vec![ContentPart::Text("x".into()); 2],
        vec![ContentPart::Structured(serde_json::Value::Null)],
    ] {
        let result = text_input(message(parts), 4);
        assert_eq!(result, Err(RuntimeError::Unsupported));
    }
}

#[test]
fn reject_alternate_encodings_and_never_offer_retry_after_uncertainty() {
    let id = Uuid::new_v4();
    let canonical = ExecutionId::new(id.to_string()).expect("id");
    let alias = ExecutionId::new(id.simple().to_string()).expect("alias");
    assert_eq!(exact_id(&canonical), Ok(id));
    assert_eq!(exact_id(&alias), Err(RuntimeError::InvalidIdentifier));
    assert_eq!(rejection(&SubmitError::OutcomeUnknown), unknown());
    assert_eq!(read_error(TurnReadError::Gap), unknown());
    assert_eq!(read_error(TurnReadError::Indeterminate), unknown());
    assert_eq!(
        read_error(TurnReadError::InvalidCursor),
        RuntimeError::InvalidIdentifier
    );
    assert!(!rejection(&SubmitError::Capacity).is_retryable());
    let conflict = rejection(&SubmitError::Receipt(InputError::Conflict));
    assert!(matches!(conflict, RuntimeError::Conflict { .. }));
}
