use super::*;

#[test]
fn advisory_lag_preserves_the_receipt_and_missing_lifecycle_invalidates_only_its_session() {
    let mut book = super::super::turn_book::TurnBook::default();
    let mut publications = std::collections::HashMap::new();
    for session in ["parent", "other"] {
        let receipt = book.publishing(session, 1, TurnId::new("one").expect("id"));
        publications.insert(
            session.to_owned(),
            Publication {
                requested: None,
                current: Some(receipt),
            },
        );
    }
    let completion = book.pending_publication("parent").expect("live");
    forget_lost_turn(&mut publications, "parent", false);
    assert!(book.pending_publication("parent").is_some());
    assert!(!completion.has_changed().expect("receipt still live"));
    forget_lost_turn(&mut publications, "parent", true);
    assert!(completion.has_changed().is_err());
    assert!(book.pending_publication("other").is_some());
}
