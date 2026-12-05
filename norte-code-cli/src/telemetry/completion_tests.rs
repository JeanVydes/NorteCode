//! The telemetry command's parser and its completions.

use super::WindowArg;
use clap::ValueEnum;

use super::{flags, parse, window_values};

#[test]
fn the_window_flag_defaults_to_everything() {
    let parsed = parse(&[]).expect("overview parses");
    assert_eq!(parsed.window, WindowArg::All);
}

#[test]
fn every_window_spelling_parses() {
    for word in window_values() {
        let parsed = parse(&["--window", &word]).expect("window parses");
        assert_eq!(
            parsed.window.to_possible_value().expect("value").get_name(),
            word
        );
    }
}

#[test]
fn an_unknown_window_is_refused_with_the_valid_ones() {
    let error = parse(&["--window", "fortnight"]).expect_err("refused");
    for word in window_values() {
        assert!(error.contains(&word), "{error} names {word}");
    }
}

#[test]
fn recent_takes_a_count_and_json_is_a_flag() {
    let parsed = parse(&["--recent", "5", "--json"]).expect("flags parse");
    assert_eq!(parsed.recent, Some(5));
    assert!(parsed.json);
}

#[test]
fn every_long_flag_is_read_from_the_parser() {
    let names = flags();
    for flag in ["--window", "--recent", "--json"] {
        assert!(names.contains(&flag.to_owned()), "{flag}: {names:?}");
    }
}
