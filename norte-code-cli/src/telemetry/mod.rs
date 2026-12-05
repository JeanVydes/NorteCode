#![allow(clippy::all, clippy::pedantic)]

//! Telemetry subcommands: `norte service telemetry …`.
//!
//! The figures come from the running service: the overview is computed there
//! and this only asks for it. A service that is not up is an error with the
//! URL in it, because the numbers would otherwise look like an empty history.

use clap::{Subcommand, ValueEnum};

mod completion;
use norte_code_wire::{TelemetryOverview, TelemetryWindow};

use crate::output;

#[derive(Subcommand, Debug)]
pub(crate) enum Command {
    /// Print the telemetry overview: totals, series and per-provider,
    /// model and session buckets.
    Overview {
        /// How far back to look.
        #[arg(long, value_enum, default_value_t = WindowArg::All)]
        window: WindowArg,
        /// How many recent requests to include.
        #[arg(long)]
        recent: Option<usize>,
        /// Print the whole answer as JSON instead of a summary.
        #[arg(long)]
        json: bool,
    },
}

/// How far back an overview looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum WindowArg {
    /// The last hour.
    Hour,
    /// The last day.
    Day,
    /// The last week.
    Week,
    /// The last 30 days.
    Month,
    /// Everything the store has.
    All,
}

impl From<WindowArg> for TelemetryWindow {
    fn from(value: WindowArg) -> Self {
        match value {
            WindowArg::Hour => Self::LastHour,
            WindowArg::Day => Self::LastDay,
            WindowArg::Week => Self::LastWeek,
            WindowArg::Month => Self::Last30Days,
            WindowArg::All => Self::All,
        }
    }
}

pub(crate) fn run(command: Option<Command>) -> Result<(), String> {
    match command.unwrap_or(Command::Overview {
        window: WindowArg::All,
        recent: None,
        json: false,
    }) {
        Command::Overview {
            window,
            recent,
            json,
        } => overview(window, recent, json),
    }
}

fn overview(window: WindowArg, recent: Option<usize>, json: bool) -> Result<(), String> {
    let url = crate::service::service_url();
    if !crate::service::probe(&url) {
        return Err(format!(
            "the service is not running at {url}; start it with `norte service up`"
        ));
    }
    let overview = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start the runtime: {error}"))?
        .block_on(async {
            crate::providers::build_client(&url)?
                .telemetry_overview(window.into(), recent)
                .await
                .map_err(|error| format!("{error}"))
        })?;
    if json {
        let body = serde_json::to_string_pretty(&overview)
            .map_err(|error| format!("could not serialize the overview: {error}"))?;
        println!("{body}");
        return Ok(());
    }
    print_summary(&overview);
    Ok(())
}

/// Prints the window's totals and the busiest entries of each grouping.
fn print_summary(overview: &TelemetryOverview) {
    let summary = &overview.summary;
    output::print_heading(&format!("Telemetry · window {}", overview.window));
    println!();
    output::print_kv("Requests", &summary.requests.to_string());
    output::print_kv("Answered", &summary.ok.to_string());
    output::print_kv("Errors", &summary.errors.to_string());
    output::print_kv("Cancelled", &summary.cancelled.to_string());
    output::print_kv("Rate limited", &summary.rate_limited.to_string());
    output::print_kv("Reconstructed", &summary.reconstructed.to_string());
    output::print_kv("Retries", &summary.retries.to_string());
    output::print_kv(
        "Tokens",
        &format!(
            "{} in · {} out · {} cached",
            summary.input_tokens, summary.output_tokens, summary.cache_read_tokens
        ),
    );
    output::print_kv("Cost reported", &format!("${:.4}", summary.cost_usd));
    output::print_kv("Sessions", &summary.sessions.to_string());
    output::print_kv("Turns", &summary.turns.to_string());
    if let Some(first) = &overview.first {
        output::print_kv("First request", first);
    }
    if let Some(last) = &overview.last {
        output::print_kv("Last request", last);
    }
    for (heading, buckets) in [
        ("Providers", &overview.providers),
        ("Models", &overview.models),
        ("Sessions", &overview.sessions),
    ] {
        if buckets.is_empty() {
            continue;
        }
        println!();
        output::print_heading(heading);
        for bucket in top(buckets, 10) {
            println!(
                "  {} {} requests · {} tokens · ${:.4}",
                output::bold(&bucket.key),
                bucket.requests,
                bucket.input_tokens.saturating_add(bucket.output_tokens),
                bucket.cost_usd
            );
        }
    }
}

/// The `limit` buckets with the most requests, busiest first.
fn top(buckets: &[norte_code_wire::Bucket], limit: usize) -> Vec<&norte_code_wire::Bucket> {
    let mut sorted: Vec<&norte_code_wire::Bucket> = buckets.iter().collect();
    sorted.sort_by(|left, right| {
        right
            .requests
            .cmp(&left.requests)
            .then_with(|| left.key.cmp(&right.key))
    });
    sorted.truncate(limit);
    sorted
}
