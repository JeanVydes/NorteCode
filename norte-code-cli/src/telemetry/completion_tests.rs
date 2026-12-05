//! The telemetry command's parser and its completions.

use super::{Command, WindowArg};
use clap::ValueEnum;

use super::{completions, flags, parse, window_values};

#[test]
fn the_window_flag_defaults_to_everything() {
    let Command::Overview { window, .. } = parse(&["overview"]).expect("overview parses");
    assert_eq!(window, WindowArg::All);
}

#[test]
fn every_window_spelling_parses() {
    for word in window_values() {
        let parsed = parse(&["overview", "--window", &word]).expect("window parses");
        let Command::Overview { window, .. } = parsed;
        assert_eq!(window.to_possible_value().expect("value").get_name(), word);
    }
}

#[test]
fn an_unknown_window_is_refused_with_the_valid_ones() {
    let error = parse(&["overview", "--window", "fortnight"]).expect_err("refused");
    for word in window_values() {
        assert!(error.contains(&word), "{error} names {word}");
    }
}

#[test]
fn recent_takes_a_count_and_json_is_a_flag() {
    let Command::Overview { recent, json, .. } =
        parse(&["overview", "--recent", "5", "--json"]).expect("flags parse");
    assert_eq!(recent, Some(5));
    assert!(json);
}

#[test]
fn completions_name_the_subcommand_and_its_flags() {
    let words = completions();
    assert!(words.contains(&"overview"));
    assert!(words.contains(&"--window"));
    for flag in flags() {
        assert!(words.contains(&flag.as_str()), "{flag} completes");
    }
}
