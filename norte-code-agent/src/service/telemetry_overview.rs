//! Computing the telemetry overview from stored request rows.
//!
//! One pass over the window's rows fills every bucket: the summary, the hour
//! and day series, and the per provider, model and session groupings. The
//! interface receives distributions, not rows, so its work does not grow with
//! the size of the history.

use std::collections::{BTreeMap, BTreeSet};

use norte_code_core::request_record::RequestRecord;
use norte_code_wire::{
    Bucket, Dist, RequestSummary, SeriesBucket, TelemetryOverview, TelemetryWindow, UsageCoverage,
};

/// Below this generation time a tokens-per-second figure is noise, not speed.
const MIN_DECODE_S: f64 = 0.5;

/// Below this many answer tokens the same is true: a handful of tokens over a
/// short window reads as an enormous rate, not as a fast provider.
const MIN_RATE_TOKENS: u64 = 8;

/// How many recent requests an overview carries when the caller does not say.
pub const DEFAULT_RECENT: usize = 100;

/// Accumulates one bucket's counters and metric samples.
#[derive(Default)]
struct Acc {
    requests: u64,
    ok: u64,
    errors: u64,
    cancelled: u64,
    reconstructed: u64,
    rate_limited: u64,
    retries: u64,
    cache_hits: u64,
    turns: BTreeSet<(String, u64)>,
    sessions: BTreeSet<String>,
    tools: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    reasoning_tokens: u64,
    cost_usd: f64,
    cost_reported: u64,
    unpriced: u64,
    usage_coverage: UsageCoverage,
    first: Option<String>,
    last: Option<String>,
    samples: BTreeMap<&'static str, Vec<f64>>,
}

/// Percentile by linear interpolation over an already sorted slice.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    // The percentile is a position: a request past the last one reads the
    // last, instead of indexing out of bounds.
    #[allow(clippy::cast_precision_loss)]
    let last = sorted.len().saturating_sub(1) as f64;
    let k = last * p.clamp(0.0, 100.0) / 100.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let lo = k.floor() as usize;
    let (Some(low), Some(high)) = (sorted.get(lo), sorted.get(lo.saturating_add(1))) else {
        return sorted.get(lo).copied().unwrap_or(0.0);
    };
    low + (high - low) * (k - lo as f64)
}

fn dist(values: &[f64]) -> Option<Dist> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    #[allow(clippy::cast_precision_loss)]
    let n = sorted.len() as f64;
    let sum: f64 = sorted.iter().sum();
    Some(Dist {
        n: values.len() as u64,
        mean: sum / n,
        median: percentile(&sorted, 50.0),
        p90: percentile(&sorted, 90.0),
        p99: percentile(&sorted, 99.0),
        min: sorted.first().copied().unwrap_or(0.0),
        max: sorted.last().copied().unwrap_or(0.0),
        sum,
    })
}

fn ratio(num: Option<u64>, den: Option<u64>, scale: f64) -> Option<f64> {
    let (num, den) = (num?, den?);
    if den == 0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    Some(num as f64 / den as f64 * scale)
}

fn ttft_duration_pct(record: &RequestRecord) -> Option<f64> {
    let ttft = record.first_token_ms?;
    if record.duration_ms == 0 || ttft > record.duration_ms {
        return None;
    }
    ratio(Some(ttft), Some(record.duration_ms), 100.0)
}

fn cache_hit_pct(record: &RequestRecord) -> Option<f64> {
    let (read, input) = (record.cache_read_tokens?, record.input_tokens?);
    if read > input {
        return None;
    }
    ratio(Some(read), Some(input), 100.0)
}

fn decode_seconds(record: &RequestRecord) -> Option<f64> {
    let (duration, ttft) = (record.duration_ms, record.first_token_ms?);
    if duration <= ttft {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    let seconds = duration.saturating_sub(ttft) as f64 / 1000.0;
    Some(seconds)
}

fn reliable_decode_seconds(record: &RequestRecord) -> Option<f64> {
    decode_seconds(record)
        .filter(|seconds| *seconds >= MIN_DECODE_S)
        .filter(|_| {
            record
                .output_tokens
                .is_some_and(|tokens| tokens >= MIN_RATE_TOKENS)
        })
}

/// Counts what one request reported into a coverage, so the summary and the
/// time buckets agree on what "covered" means. A local trait because the
/// coverage type lives in the wire crate and cannot gain methods here.
trait ObserveUsage {
    fn observe(&mut self, record: &RequestRecord);
}

impl ObserveUsage for UsageCoverage {
    fn observe(&mut self, record: &RequestRecord) {
        self.input = self
            .input
            .saturating_add(u64::from(record.input_tokens.is_some()));
        self.output = self
            .output
            .saturating_add(u64::from(record.output_tokens.is_some()));
        self.reasoning = self
            .reasoning
            .saturating_add(u64::from(record.reasoning_tokens.is_some()));
        self.cache_read = self
            .cache_read
            .saturating_add(u64::from(record.cache_read_tokens.is_some()));
        self.cache_write = self
            .cache_write
            .saturating_add(u64::from(record.cache_write_tokens.is_some()));
        self.estimated_input = self
            .estimated_input
            .saturating_add(u64::from(record.estimated_input_tokens.is_some()));
    }
}

impl Acc {
    #[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
    fn add(&mut self, record: &RequestRecord) {
        self.requests = self.requests.saturating_add(1);
        self.turns.insert((record.session.clone(), record.turn));
        self.sessions.insert(record.session.clone());
        self.retries = self
            .retries
            .saturating_add(u64::from(record.retry_count.unwrap_or(0)));
        match record.status {
            norte_code_core::request_record::RequestStatus::Ok => {
                self.ok = self.ok.saturating_add(1);
            }
            norte_code_core::request_record::RequestStatus::Error => {
                self.errors = self.errors.saturating_add(1);
            }
            norte_code_core::request_record::RequestStatus::Cancelled => {
                self.cancelled = self.cancelled.saturating_add(1);
            }
            norte_code_core::request_record::RequestStatus::Reconstructed => {
                self.reconstructed = self.reconstructed.saturating_add(1);
            }
        }
        if record.error_kind == Some(norte_code_wire::ErrorKind::RateLimited)
            || record.http_status == Some(429)
        {
            self.rate_limited = self.rate_limited.saturating_add(1);
        }
        if record.cache_hit {
            self.cache_hits = self.cache_hits.saturating_add(1);
        }
        self.tools = self
            .tools
            .saturating_add(u64::try_from(record.tool_calls.len()).unwrap_or(u64::MAX));
        self.usage_coverage.observe(record);
        self.input_tokens = self
            .input_tokens
            .saturating_add(record.input_tokens.unwrap_or(0));
        self.output_tokens = self
            .output_tokens
            .saturating_add(record.output_tokens.unwrap_or(0));
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(record.cache_read_tokens.unwrap_or(0));
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(record.cache_write_tokens.unwrap_or(0));
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_add(record.reasoning_tokens.unwrap_or(0));
        match record.cost_usd {
            Some(cost) => {
                self.cost_usd += cost;
                self.cost_reported = self.cost_reported.saturating_add(1);
            }
            None => self.unpriced = self.unpriced.saturating_add(1),
        }
        // UTC always: the string is compared and sliced, which only holds
        // when every timestamp carries the same offset.
        let started = record.started_at.to_rfc3339();
        if self
            .first
            .as_deref()
            .is_none_or(|first| started.as_str() < first)
        {
            self.first = Some(started.clone());
        }
        if self
            .last
            .as_deref()
            .is_none_or(|last| started.as_str() > last)
        {
            self.last = Some(started);
        }

        // A failed or rebuilt row has no measured latency: its tokens count in
        // the totals above, its times do not become zero samples here.
        if record.status != norte_code_core::request_record::RequestStatus::Ok {
            return;
        }
        let mut sample = |name: &'static str, value: Option<f64>| {
            if let Some(value) = value.filter(|value| value.is_finite()) {
                self.samples.entry(name).or_default().push(value);
            }
        };
        #[allow(clippy::cast_precision_loss)]
        let input = record.input_tokens.map(|value| value as f64);
        sample("input", input);
        sample(
            "cache_read",
            record.cache_read_tokens.map(|value| value as f64),
        );
        sample("output", record.output_tokens.map(|value| value as f64));
        sample(
            "reasoning",
            record.reasoning_tokens.map(|value| value as f64),
        );
        sample(
            "cache_write",
            record.cache_write_tokens.map(|value| value as f64),
        );
        sample(
            "estimated_input",
            record.estimated_input_tokens.map(|value| value as f64),
        );
        sample(
            "uncached_input",
            match (record.input_tokens, record.cache_read_tokens) {
                (Some(input), Some(cache)) => input.checked_sub(cache).map(|value| value as f64),
                _ => None,
            },
        );
        sample("cache_hit_pct", cache_hit_pct(record));
        sample(
            "output_input_pct",
            ratio(record.output_tokens, record.input_tokens, 100.0),
        );
        sample(
            "reasoning_output_pct",
            ratio(record.reasoning_tokens, record.output_tokens, 100.0),
        );
        sample("ttft_duration_pct", ttft_duration_pct(record));
        // A tool-heavy turn finishes long after its last token, and a cached
        // prompt is huge: dividing either by the request's whole time reports
        // rates no provider produced. The decode rate is the answer's own
        // tokens over the window between its first and last token.
        // A request that answered nothing has no decode rate: a zero would
        // not be a slow sample but a missing measurement, and it drags the
        // mean and the minimum down as if the provider had produced nothing
        // per second.
        sample(
            "decode_tps",
            reliable_decode_seconds(record).and_then(|seconds| {
                record.output_tokens.filter(|out| *out > 0).map(|out| {
                    #[allow(clippy::cast_precision_loss)]
                    {
                        out as f64 / seconds
                    }
                })
            }),
        );
        sample(
            "last_token_tps",
            match (
                record.output_tokens,
                record.first_token_ms,
                record.last_token_ms,
            ) {
                (Some(out), Some(first), Some(last))
                    if out >= MIN_RATE_TOKENS && last > first && last <= record.duration_ms =>
                {
                    // The same minimum window as the other rates: a few tokens
                    // over a millisecond is noise, not speed.
                    let seconds = last.saturating_sub(first) as f64 / 1000.0;
                    (seconds >= MIN_DECODE_S).then(|| {
                        #[allow(clippy::cast_precision_loss)]
                        {
                            out as f64 / seconds
                        }
                    })
                }
                _ => None,
            },
        );
        // Prefill is the prompt read before the first token: only the part of
        // it that was not served from cache is actually processed then.
        sample(
            "prefill_tps",
            record.first_token_ms.filter(|ms| *ms > 0).and_then(|ttft| {
                let prefilled = match (record.input_tokens, record.cache_read_tokens) {
                    (Some(input), Some(cached)) => input.saturating_sub(cached),
                    (Some(input), None) => input,
                    _ => return None,
                };
                #[allow(clippy::cast_precision_loss)]
                {
                    (prefilled > 0).then(|| prefilled as f64 / (ttft as f64 / 1000.0))
                }
            }),
        );
        #[allow(clippy::cast_precision_loss)]
        let duration_s = record.duration_ms as f64 / 1000.0;
        // Prompt processing and generation are two different speeds: the
        // prompt is read once (prefill), the answer is written token by token
        // (decode). Adding them into one "total" mixed the two and reported a
        // rate that is neither, so the total is the answer's own window too.
        sample(
            "total_tps",
            record
                .output_tokens
                .filter(|tokens| *tokens >= MIN_RATE_TOKENS)
                .filter(|_| duration_s >= MIN_DECODE_S)
                .map(|tokens| {
                    #[allow(clippy::cast_precision_loss)]
                    {
                        tokens as f64 / duration_s
                    }
                }),
        );
        #[allow(clippy::cast_precision_loss)]
        {
            sample("duration_ms", Some(record.duration_ms as f64));
            sample(
                "ttft_ms",
                record
                    .first_token_ms
                    .filter(|value| *value <= record.duration_ms)
                    .map(|value| value as f64),
            );
            sample(
                "first_text_ms",
                record
                    .first_text_ms
                    .filter(|value| *value <= record.duration_ms)
                    .map(|value| value as f64),
            );
            sample(
                "last_token_ms",
                record
                    .last_token_ms
                    .filter(|value| *value <= record.duration_ms)
                    .map(|value| value as f64),
            );
            sample(
                "chunks",
                record.stream_chunk_count.map(|value| value as f64),
            );
            sample(
                "max_gap_ms",
                record
                    .max_inter_chunk_gap_ms
                    .filter(|value| *value <= record.duration_ms)
                    .map(|value| value as f64),
            );
        }
        sample(
            "ms_per_chunk_post_ttft",
            match (
                record.duration_ms,
                record.first_token_ms,
                record.stream_chunk_count,
            ) {
                (duration, Some(ttft), Some(chunks)) if chunks >= 2 && duration > ttft =>
                {
                    #[allow(clippy::cast_precision_loss)]
                    Some(duration.saturating_sub(ttft) as f64 / chunks.saturating_sub(1) as f64)
                }
                _ => None,
            },
        );
    }

    fn into_bucket(self, key: String) -> Bucket {
        let dist = self
            .samples
            .iter()
            .filter_map(|(name, values)| dist(values).map(|d| ((*name).to_owned(), d)))
            .collect();
        Bucket {
            key,
            requests: self.requests,
            ok: self.ok,
            errors: self.errors,
            cancelled: self.cancelled,
            reconstructed: self.reconstructed,
            rate_limited: self.rate_limited,
            retries: self.retries,
            cache_hits: self.cache_hits,
            turns: self.turns.len() as u64,
            sessions: self.sessions.len() as u64,
            tools: self.tools,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
            reasoning_tokens: self.reasoning_tokens,
            cost_usd: self.cost_usd,
            cost_reported: self.cost_reported,
            unpriced: self.unpriced,
            first: self.first,
            last: self.last,
            dist,
            usage_coverage: self.usage_coverage,
        }
    }
}

/// A time bucket, accumulated apart from the grouping buckets.
#[derive(Default)]
struct TimeAcc {
    requests: u64,
    input: u64,
    output: u64,
    cache_read: u64,
    cost: f64,
    cost_reported: u64,
    unpriced: u64,
    ttft_total: u64,
    duration_total: u64,
    /// Requests with both a TTFT and a duration measured: the TTFT total and
    /// the duration total are only ever added together, so one count serves
    /// both means.
    latency_n: u64,
    usage_coverage: UsageCoverage,
}

impl TimeAcc {
    fn add(&mut self, record: &RequestRecord) {
        self.requests = self.requests.saturating_add(1);
        self.input = self.input.saturating_add(record.input_tokens.unwrap_or(0));
        self.output = self
            .output
            .saturating_add(record.output_tokens.unwrap_or(0));
        self.cache_read = self
            .cache_read
            .saturating_add(record.cache_read_tokens.unwrap_or(0));
        self.usage_coverage.observe(record);
        match record.cost_usd {
            Some(cost) => {
                self.cost += cost;
                self.cost_reported = self.cost_reported.saturating_add(1);
            }
            None => self.unpriced = self.unpriced.saturating_add(1),
        }
        if record.status == norte_code_core::request_record::RequestStatus::Ok
            && let Some(ttft) = record.first_token_ms
            && ttft <= record.duration_ms
        {
            self.ttft_total = self.ttft_total.saturating_add(ttft);
            self.duration_total = self.duration_total.saturating_add(record.duration_ms);
            self.latency_n = self.latency_n.saturating_add(1);
        }
    }

    fn into_bucket(self, bucket: String) -> SeriesBucket {
        #[allow(clippy::cast_precision_loss)]
        let ttft_avg_ms = if self.latency_n > 0 {
            self.ttft_total as f64 / self.latency_n as f64
        } else {
            0.0
        };
        #[allow(clippy::cast_precision_loss)]
        let duration_avg_ms = if self.latency_n > 0 {
            self.duration_total as f64 / self.latency_n as f64
        } else {
            0.0
        };
        SeriesBucket {
            bucket,
            requests: self.requests,
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cost: self.cost,
            cost_reported: self.cost_reported,
            unpriced: self.unpriced,
            ttft_avg_ms,
            ttft_n: self.latency_n,
            duration_avg_ms,
            duration_n: self.latency_n,
            usage_coverage: self.usage_coverage,
        }
    }
}

/// One recent request, trimmed.
fn summary_of(record: &RequestRecord) -> RequestSummary {
    RequestSummary {
        id: record.id.clone(),
        session: record.session.clone(),
        turn: record.turn,
        provider: record.provider.clone(),
        model: record.model.clone(),
        resolved_model: record.resolved_model.clone(),
        started_at: record.started_at.to_rfc3339(),
        duration_ms: record.duration_ms,
        first_token_ms: record.first_token_ms,
        first_text_ms: record.first_text_ms,
        input_tokens: record.input_tokens,
        output_tokens: record.output_tokens,
        cache_read_tokens: record.cache_read_tokens,
        cost_usd: record.cost_usd,
        status: record.status.as_str().to_owned(),
        chunks: record.stream_chunk_count,
        max_gap_ms: record.max_inter_chunk_gap_ms,
        tool_calls: record.tool_calls.clone(),
    }
}

/// Computes the overview of `rows`, which must already be limited to the
/// window and sorted oldest first.
#[must_use]
pub fn compute(
    rows: &[RequestRecord],
    window: TelemetryWindow,
    recent: usize,
    generated_at: String,
) -> TelemetryOverview {
    let mut summary = Acc::default();
    let mut providers: BTreeMap<String, Acc> = BTreeMap::new();
    let mut models: BTreeMap<String, Acc> = BTreeMap::new();
    let mut sessions: BTreeMap<String, Acc> = BTreeMap::new();
    let mut hourly: BTreeMap<String, TimeAcc> = BTreeMap::new();
    let mut daily: BTreeMap<String, TimeAcc> = BTreeMap::new();

    for record in rows {
        summary.add(record);
        providers
            .entry(record.provider.clone())
            .or_default()
            .add(record);
        models
            .entry(format!("{}/{}", record.provider, record.model))
            .or_default()
            .add(record);
        sessions
            .entry(record.session.clone())
            .or_default()
            .add(record);
        // UTC always: the string is compared and sliced, which only holds
        // when every timestamp carries the same offset.
        let started = record.started_at.to_rfc3339();
        let hour = started.get(..13).unwrap_or(&started).to_owned();
        let day = started.get(..10).unwrap_or(&started).to_owned();
        hourly.entry(hour).or_default().add(record);
        daily.entry(day).or_default().add(record);
    }

    let sort = |mut buckets: Vec<Bucket>| {
        buckets.sort_by(|left, right| {
            right
                .requests
                .cmp(&left.requests)
                .then(left.key.cmp(&right.key))
        });
        buckets
    };
    let recent_start = rows.len().saturating_sub(recent);
    TelemetryOverview {
        window: window.label().to_owned(),
        generated_at,
        first: rows.first().map(|record| record.started_at.to_rfc3339()),
        last: rows.last().map(|record| record.started_at.to_rfc3339()),
        summary: summary.into_bucket("all".to_owned()),
        hourly: hourly
            .into_iter()
            .map(|(key, acc)| acc.into_bucket(key))
            .collect(),
        daily: daily
            .into_iter()
            .map(|(key, acc)| acc.into_bucket(key))
            .collect(),
        providers: sort(
            providers
                .into_iter()
                .map(|(key, acc)| acc.into_bucket(key))
                .collect(),
        ),
        models: sort(
            models
                .into_iter()
                .map(|(key, acc)| acc.into_bucket(key))
                .collect(),
        ),
        sessions: sort(
            sessions
                .into_iter()
                .map(|(key, acc)| acc.into_bucket(key))
                .collect(),
        ),
        recent: rows
            .get(recent_start..)
            .unwrap_or_default()
            .iter()
            .map(summary_of)
            .collect(),
        recent_truncated: recent_start > 0,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/service/telemetry_overview.rs"]
mod tests;
