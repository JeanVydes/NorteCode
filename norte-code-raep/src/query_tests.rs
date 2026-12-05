//! Query-string splitting.

use super::pairs;

#[test]
fn a_repeated_key_keeps_every_value_in_order() {
    assert_eq!(
        pairs("filter=a=1&filter=b=2&limit=3"),
        [
            ("filter".to_owned(), "a=1".to_owned()),
            ("filter".to_owned(), "b=2".to_owned()),
            ("limit".to_owned(), "3".to_owned()),
        ]
    );
}

#[test]
fn a_value_is_percent_decoded() {
    assert_eq!(
        pairs("filter=duration_ms%3E%3D1000&order=-duration_ms"),
        [
            ("filter".to_owned(), "duration_ms>=1000".to_owned()),
            ("order".to_owned(), "-duration_ms".to_owned()),
        ]
    );
}

#[test]
fn a_plus_is_a_space_and_an_empty_string_has_no_pairs() {
    assert_eq!(pairs("q=a+b"), [("q".to_owned(), "a b".to_owned())]);
    assert_eq!(pairs(""), Vec::new());
}
