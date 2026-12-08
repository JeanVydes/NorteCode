//! The backend word is a closed set, parsed once.

use std::str::FromStr;

use crate::storage::Backend;

#[test]
fn every_backend_round_trips_through_its_word() {
    for backend in Backend::ALL {
        assert_eq!(Backend::from_str(backend.as_str()), Ok(*backend));
        assert_eq!(backend.to_string(), backend.as_str());
    }
}

#[test]
fn an_unknown_word_names_the_backends() {
    let error = Backend::from_str("postgres").expect_err("not a backend");
    let message = error.to_string();
    assert!(message.contains("postgres"));
    for backend in Backend::ALL {
        assert!(message.contains(backend.as_str()));
    }
}

#[test]
fn only_memory_skips_the_disk() {
    assert!(!Backend::Memory.is_durable());
    assert!(Backend::Sqlite.is_durable());
    assert!(Backend::Jsonl.is_durable());
}

#[test]
fn sqlite_is_the_default() {
    assert_eq!(Backend::default(), Backend::Sqlite);
}
