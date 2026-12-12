use super::{Candidate, HashSet, Message, RetentionPolicy, check_seed, nominate};
struct Ticket(u8);
impl RetentionPolicy for Ticket {
    fn nominate(&self, _: &[Candidate]) -> Option<u8> {
        Some(self.0)
    }
}

#[test]
fn nominations_never_reference_seeded_pinned_recent_or_unoffered_rows() {
    let history = [
        Message::user("previous seed"),
        Message::user("pinned"),
        Message::user("eligible"),
        Message::assistant("model"),
        Message::user("protected tail"),
    ];
    let pins = HashSet::from([1]);
    assert_eq!(
        nominate(&Ticket(0), &history, &pins, 4, 1).ok(),
        Some(Some(2))
    );
    assert!(nominate(&Ticket(1), &history, &pins, 4, 1).is_err());
}

#[test]
fn oversized_or_unknown_whole_seed_never_proceeds() {
    let history = [Message::user("large".repeat(100))];
    assert!(check_seed(&history, None).is_err());
    assert!(check_seed(&history, Some(100)).is_err());
    assert!(check_seed(&history, Some(5000)).is_ok());
    assert!(
        nominate(
            &Ticket(0),
            &[Message::user("x".repeat(2049))],
            &HashSet::new(),
            1,
            0
        )
        .is_err()
    );
}
