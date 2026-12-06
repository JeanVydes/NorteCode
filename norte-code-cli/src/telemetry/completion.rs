//! Parsing and completion for the telemetry command.

#[cfg(test)]
use clap::{CommandFactory as _, Parser};

#[cfg(test)]
use super::OverviewArgs;
#[cfg(test)]
use super::WindowArg;
#[cfg(test)]
use clap::ValueEnum;

/// Parses one telemetry command line, as a shell would split it.
///
/// # Errors
///
/// Returns the message clap wrote when the words do not form a command.
/// The overview flags as clap parses them on their own.
#[cfg(test)]
#[derive(Debug, Parser)]
#[command(name = "telemetry", no_binary_name = true)]
struct Telemetry {
    #[command(flatten)]
    args: OverviewArgs,
}

#[cfg(test)]
pub(crate) fn parse(words: &[&str]) -> Result<OverviewArgs, String> {
    Telemetry::try_parse_from(words.iter().copied())
        .map(|parsed| parsed.args)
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
#[path = "../../tests/unit/telemetry/completion.rs"]
mod tests;
