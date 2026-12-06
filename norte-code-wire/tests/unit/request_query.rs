//! The request-ledger query: its clauses, its validation and its paging.

use super::Match;

#[test]
fn a_word_becomes_the_match_it_spells() {
    assert_eq!(Match::parse("gpt"), Match::Eq("gpt".to_owned()));
    assert_eq!(Match::parse("gpt*"), Match::Prefix("gpt".to_owned()));
    assert_eq!(Match::parse("~sol"), Match::Contains("sol".to_owned()));
    assert_eq!(Match::parse(">=5"), Match::Min("5".to_owned()));
    assert_eq!(Match::parse("<=5"), Match::Max("5".to_owned()));
    assert_eq!(
        Match::parse("ok|error"),
        Match::In(vec!["ok".to_owned(), "error".to_owned()])
    );
    assert_eq!(Match::parse("null"), Match::Null);
    assert_eq!(Match::parse("!null"), Match::NotNull);
}
