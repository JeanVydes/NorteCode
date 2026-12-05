//! Parsing and completion for the telemetry command.

use clap::Parser;

use super::Command;
#[cfg(test)]
use super::WindowArg;
#[cfg(test)]
use clap::{CommandFactory, ValueEnum};

/// The telemetry command as clap parses it on its own.
///
/// A subcommand enum is only a piece of a parser, so this names it as one to
/// read its flags and to parse a line without the rest of `norte`.
#[derive(Debug, Parser)]
#[command(name = "telemetry", no_binary_name = true)]
struct Telemetry {
    #[command(subcommand)]
    command: Command,
}

/// The words that complete `norte service telemetry`.
#[cfg(test)]
pub(crate) fn completions() -> Vec<&'static str> {
    vec!["overview", "--window", "--recent", "--json"]
}

/// Parses one telemetry command line, as a shell would split it.
///
/// # Errors
///
/// Returns the message clap wrote when the words do not form a command.
#[cfg(test)]
pub(crate) fn parse(words: &[&str]) -> Result<Command, String> {
    Telemetry::try_parse_from(words.iter().copied())
        .map(|parsed| parsed.command)
        .map_err(|error| error.to_string())
}

/// The window names clap accepts for `--window`, read from the argument
/// itself so a completion cannot drift from the parser.
#[cfg(test)]
pub(crate) fn window_values() -> Vec<String> {
    WindowArg::value_variants()
        .iter()
        .filter_map(|variant| variant.to_possible_value())
        .map(|value| value.get_name().to_owned())
        .collect()
}

/// Every long flag of the command, read from clap.
#[cfg(test)]
#[must_use]
pub(crate) fn flags() -> Vec<String> {
    Telemetry::command()
        .get_arguments()
        .filter_map(|argument| argument.get_long().map(|long| format!("--{long}")))
        .collect()
}

#[cfg(test)]
#[path = "completion_tests.rs"]
mod tests;
