//! Correlate an HTTP submission with its public receipt on either transport.
use crate::{DecodedEvent, ReceivedKind, TurnId};
use norte_code_wire::SessionKey;

/// One posted input. Its ID correlates messages; only a matching host receipt
/// confirms admission, including queued admission. It does not imply delivery.
#[derive(Clone, Debug)]
pub struct PromptSubmission {
    session: SessionKey,
    submitted: TurnId,
    admitted: bool,
}

impl PromptSubmission {
    pub(super) fn pending(session: &str, id: TurnId) -> Self {
        Self {
            session: SessionKey::new(session),
            submitted: id,
            admitted: false,
        }
    }

    /// The exact ID placed on the input, including before admission.
    #[must_use]
    pub fn submitted_id(&self) -> &TurnId {
        &self.submitted
    }

    /// The admitted ID, never inferred from an HTTP 202 or a neighboring turn.
    #[must_use]
    pub fn admitted_id(&self) -> Option<&TurnId> {
        self.admitted.then_some(&self.submitted)
    }

    /// Accept only a host receipt naming this exact session and input in both
    /// the RAEP envelope and payload. Steering receipts are not turn admission.
    pub fn observe_acceptance(&mut self, event: &DecodedEvent) -> bool {
        let matches = event.session.as_ref() == Some(&self.session)
            && event.turn_id.as_ref() == Some(&self.submitted)
            && matches!(&event.kind, ReceivedKind::InputAccepted(input) if input.turn_id == self.submitted.as_str());
        self.admitted |= matches;
        matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use raep_types::{Envelope, FrameType, StandardFrameType};
    use serde_json::json;

    fn accept(session: &str, envelope_id: Option<&str>, payload_id: &str) -> DecodedEvent {
        let mut frame = Envelope::new(
            FrameType::Standard(StandardFrameType::UserInputAccepted),
            json!({"turn_id":payload_id,"origin":{"kind":"user"},"position":1,"content":[]}),
            0,
        );
        frame.session_id = session.to_owned();
        frame.turn_id = envelope_id.map(|id| TurnId::new(id).expect("turn"));
        crate::decode_frame(&frame)
            .expect("wire decode")
            .expect("event")
    }

    #[test]
    fn admission_requires_the_same_session_and_both_names_even_for_queued_input() {
        let id = TurnId::new("one-input").expect("id");
        let mut post = PromptSubmission::pending("session-a", id.clone());
        for unrelated in [
            accept("session-b", Some("one-input"), "one-input"),
            accept("session-a", Some("other"), "other"),
            accept("session-a", Some("one-input"), "other"),
            accept("session-a", None, "one-input"),
        ] {
            assert!(!post.observe_acceptance(&unrelated));
            assert_eq!(post.admitted_id(), None);
        }
        let ours = accept("session-a", Some("one-input"), "one-input");
        assert!(post.observe_acceptance(&ours));
        assert_eq!(post.admitted_id(), Some(&id));
    }
}
