#![allow(clippy::all, clippy::pedantic)]

//! Telemetry subcommands: `norte service telemetry …`.
//!
//! The figures come from the running service: the overview is computed there
//! and this only asks for it and lays it out. A service that is not up is an
//! error with the URL in it, because the numbers would otherwise look like an
//! empty history.

use clap::{Subcommand, ValueEnum};

mod completion;
mod series;
use norte_code_wire::{
    Bucket, Dist, RequestSummary, SeriesBucket, TelemetryOverview, TelemetryWindow,
};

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
    print_totals(&overview);
    print_series(&overview);
    print_buckets("Providers", &overview.providers);
    print_buckets("Models", &overview.models);
    print_buckets("Sessions", &overview.sessions);
    print_recent(&overview);
    Ok(())
}

/// The window's totals, every counter the payload carries.
fn print_totals(overview: &TelemetryOverview) {
    let summary = &overview.summary;
    output::print_heading(&format!("Telemetry · window {}", overview.window));
    output::print_kv("Generated", &overview.generated_at);
    println!();
    output::print_kv("Requests", &summary.requests.to_string());
    output::print_kv(
        "Outcomes",
        &format!(
            "{} answered · {} errors · {} cancelled · {} rate limited · {} reconstructed",
            summary.ok,
            summary.errors,
            summary.cancelled,
            summary.rate_limited,
            summary.reconstructed
        ),
    );
    output::print_kv("Retries", &summary.retries.to_string());
    output::print_kv(
        "Cache",
        &format!(
            "{} requests hit · {} read · {} written",
            summary.cache_hits, summary.cache_read_tokens, summary.cache_write_tokens
        ),
    );
    output::print_kv(
        "Tokens",
        &format!(
            "{} in · {} out · {} reasoning",
            summary.input_tokens, summary.output_tokens, summary.reasoning_tokens
        ),
    );
    output::print_kv(
        "Cost",
        &format!(
            "${:.4} reported over {} requests · {} unpriced",
            summary.cost_usd, summary.cost_reported, summary.unpriced
        ),
    );
    output::print_kv(
        "Activity",
        &format!(
            "{} sessions · {} turns · {} tool calls",
            summary.sessions, summary.turns, summary.tools
        ),
    );
    if let Some(first) = &overview.first {
        output::print_kv("First request", first);
    }
    if let Some(last) = &overview.last {
        output::print_kv("Last request", last);
    }
    print_distributions(&summary.dist);
}

/// The percentiles of every metric that has samples.
fn print_distributions(dist: &std::collections::BTreeMap<String, Dist>) {
    if dist.is_empty() {
        return;
    }
    println!();
    output::print_heading("Distributions");
    println!(
        "  {}",
        output::muted(&format!(
            "{:<24} {:>7} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10}",
            "metric", "n", "mean", "p50", "p90", "p99", "min", "max"
        ))
    );
    for (name, values) in dist {
        println!(
            "  {:<24} {:>7} {:>10.2} {:>10.2} {:>10.2} {:>10.2} {:>10.2} {:>10.2}",
            name,
            values.n,
            values.mean,
            values.median,
            values.p90,
            values.p99,
            values.min,
            values.max
        );
    }
}

/// The time series, one sparkline per measure.
fn print_series(overview: &TelemetryOverview) {
    for (heading, buckets) in [("Hourly", &overview.hourly), ("Daily", &overview.daily)] {
        if buckets.is_empty() {
            continue;
        }
        println!();
        output::print_heading(heading);
        for (label, values) in [
            (
                "requests",
                buckets
                    .iter()
                    .map(|b| b.requests as f64)
                    .collect::<Vec<f64>>(),
            ),
            (
                "input",
                buckets.iter().map(|b| b.input as f64).collect::<Vec<f64>>(),
            ),
            (
                "output",
                buckets
                    .iter()
                    .map(|b| b.output as f64)
                    .collect::<Vec<f64>>(),
            ),
            (
                "cached",
                buckets
                    .iter()
                    .map(|b| b.cache_read as f64)
                    .collect::<Vec<f64>>(),
            ),
            ("cost", buckets.iter().map(|b| b.cost).collect::<Vec<f64>>()),
            (
                "ttft ms",
                buckets.iter().map(|b| b.ttft_avg_ms).collect::<Vec<f64>>(),
            ),
            (
                "duration ms",
                buckets
                    .iter()
                    .map(|b| b.duration_avg_ms)
                    .collect::<Vec<f64>>(),
            ),
        ] {
            println!("  {:<12} {}", label, series::sparkline(&values));
        }
        println!(
            "  {}",
            output::muted(&format!(
                "{} buckets, {} to {}",
                buckets.len(),
                buckets.first().map_or("", |b| b.bucket.as_str()),
                buckets.last().map_or("", |b| b.bucket.as_str())
            ))
        );
        print_series_table(buckets);
    }
}

/// The series as rows, for the numbers a sparkline cannot carry.
fn print_series_table(buckets: &[SeriesBucket]) {
    println!(
        "  {}",
        output::muted(&format!(
            "{:<16} {:>8} {:>12} {:>10} {:>12} {:>8} {:>10} {:>12} {:>10}",
            "bucket", "reqs", "input", "output", "cached", "cost", "ttft ms", "dur ms", "ttft n"
        ))
    );
    for bucket in buckets {
        println!(
            "  {:<16} {:>8} {:>12} {:>10} {:>12} {:>8.4} {:>10.0} {:>12.0} {:>10}",
            bucket.bucket,
            bucket.requests,
            bucket.input,
            bucket.output,
            bucket.cache_read,
            bucket.cost,
            bucket.ttft_avg_ms,
            bucket.duration_avg_ms,
            bucket.ttft_n
        );
    }
}

/// One grouping: every bucket, busiest first, with its full row.
fn print_buckets(heading: &str, buckets: &[Bucket]) {
    if buckets.is_empty() {
        return;
    }
    println!();
    output::print_heading(heading);
    println!(
        "  {}",
        output::muted(&format!(
            "{:<44} {:>7} {:>6} {:>6} {:>6} {:>12} {:>10} {:>9}",
            "key", "reqs", "ok", "err", "tools", "input", "output", "cost"
        ))
    );
    let mut sorted: Vec<&Bucket> = buckets.iter().collect();
    sorted.sort_by(|left, right| {
        right
            .requests
            .cmp(&left.requests)
            .then_with(|| left.key.cmp(&right.key))
    });
    for bucket in sorted {
        let key: String = bucket.key.chars().take(44).collect();
        println!(
            "  {:<44} {:>7} {:>6} {:>6} {:>6} {:>12} {:>10} {:>9.4}",
            key,
            bucket.requests,
            bucket.ok,
            bucket.errors,
            bucket.tools,
            bucket.input_tokens,
            bucket.output_tokens,
            bucket.cost_usd
        );
    }
}

/// The newest requests, one line each, with what the payload reports.
fn print_recent(overview: &TelemetryOverview) {
    if overview.recent.is_empty() {
        return;
    }
    println!();
    output::print_heading("Recent requests");
    for request in overview.recent_newest_first().into_iter().take(20) {
        print_request(request);
    }
    if overview.recent_truncated {
        println!("  {}", output::muted("older requests were left out"));
    }
}

fn print_request(request: &RequestSummary) {
    let model = request.resolved_model.as_ref().map_or_else(
        || request.model.clone(),
        |resolved| format!("{} → {resolved}", request.model),
    );
    let ttft = request
        .first_token_ms
        .map_or_else(|| "-".to_owned(), |ms| format!("{ms}ms"));
    let tokens = format!(
        "{} in / {} out",
        request.input_tokens.unwrap_or_default(),
        request.output_tokens.unwrap_or_default()
    );
    let cost = request
        .cost_usd
        .map_or_else(|| "unpriced".to_owned(), |usd| format!("${usd:.4}"));
    println!(
        "  {} {} {} · {} · {} · {} · {} · {}",
        output::muted(&request.started_at),
        output::bold(&request.status),
        model,
        request.provider,
        ttft,
        tokens,
        cost,
        format_args!("{}ms", request.duration_ms)
    );
    if !request.tool_calls.is_empty() {
        println!(
            "      {}",
            output::muted(&format!("tools: {}", request.tool_calls.join(", ")))
        );
    }
}
