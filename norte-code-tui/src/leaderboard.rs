//! Rankings derived from the shared telemetry report.

/// What the ranking orders by.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum LeaderboardGroup {
    #[default]
    Usage,
    Cost,
    Input,
    Output,
    Latency,
    FirstOutput,
    FirstText,
    CacheRate,
}

impl LeaderboardGroup {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Cost => "cost",
            Self::Input => "input tokens",
            Self::Output => "output tokens",
            Self::Latency => "latency",
            Self::FirstOutput => "first output",
            Self::FirstText => "first text",
            Self::CacheRate => "cache rate",
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Usage => Self::Input,
            Self::Input => Self::Output,
            Self::Output => Self::Cost,
            Self::Cost => Self::Latency,
            Self::Latency => Self::FirstOutput,
            Self::FirstOutput => Self::FirstText,
            Self::FirstText => Self::CacheRate,
            Self::CacheRate => Self::Usage,
        }
    }

    pub(crate) fn previous(self) -> Self {
        match self {
            Self::Usage => Self::CacheRate,
            Self::Input => Self::Usage,
            Self::Output => Self::Input,
            Self::Cost => Self::Output,
            Self::Latency => Self::Cost,
            Self::FirstOutput => Self::Latency,
            Self::FirstText => Self::FirstOutput,
            Self::CacheRate => Self::FirstText,
        }
    }
}

/// The entity each row represents.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum LeaderboardSubject {
    #[default]
    Model,
    Provider,
    Session,
}

impl LeaderboardSubject {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Model => "models",
            Self::Provider => "providers",
            Self::Session => "sessions",
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Model => Self::Provider,
            Self::Provider => Self::Session,
            Self::Session => Self::Model,
        }
    }

    pub(crate) fn previous(self) -> Self {
        match self {
            Self::Model => Self::Session,
            Self::Provider => Self::Model,
            Self::Session => Self::Provider,
        }
    }
}

/// One ranked entity.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LeaderboardRow {
    pub(crate) name: String,
    pub(crate) requests: u64,
    pub(crate) turns: u64,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    input_samples: u64,
    output_samples: u64,
    pub(crate) cost_usd: f64,
    pub(crate) metric_value: f64,
    pub(crate) metric_samples: u64,
}

impl LeaderboardRow {
    pub(crate) fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
}

/// Each metric and subject pair shares one selection and one shared report.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Leaderboard {
    pub(crate) group: LeaderboardGroup,
    pub(crate) subject: LeaderboardSubject,
    pub(crate) rows: Vec<LeaderboardRow>,
}

impl Leaderboard {
    /// Builds one ranking from the overview's buckets, capped at the ten
    /// largest entries.
    ///
    /// The server already grouped the requests per provider, model and
    /// session and computed every metric; the interface only sorts and picks.
    pub(crate) fn from_buckets(
        buckets: &[norte_code_wire::Bucket],
        group: LeaderboardGroup,
        subject: LeaderboardSubject,
    ) -> Self {
        let rows: Vec<LeaderboardRow> = buckets
            .iter()
            .map(|bucket| {
                let dist = |name: &str| bucket.dist.get(name);
                let metric = |name: &str| dist(name).map_or(0.0, |d| d.mean);
                let samples_of = |name: &str| dist(name).map_or(0, |d| d.n);
                let (metric_value, metric_samples) = match group {
                    LeaderboardGroup::Usage if subject == LeaderboardSubject::Session => {
                        #[allow(clippy::cast_precision_loss)]
                        let value = bucket.input_tokens.saturating_add(bucket.output_tokens) as f64;
                        (value, bucket.requests)
                    }
                    LeaderboardGroup::Usage => {
                        #[allow(clippy::cast_precision_loss)]
                        let value = bucket.requests as f64;
                        (value, bucket.requests)
                    }
                    LeaderboardGroup::Cost => (bucket.cost_usd, bucket.requests),
                    LeaderboardGroup::Input => (metric("input"), samples_of("input")),
                    LeaderboardGroup::Output => (metric("output"), samples_of("output")),
                    LeaderboardGroup::Latency => (metric("duration_ms"), samples_of("duration_ms")),
                    LeaderboardGroup::FirstOutput => (metric("ttft_ms"), samples_of("ttft_ms")),
                    LeaderboardGroup::FirstText => {
                        (metric("first_text_ms"), samples_of("first_text_ms"))
                    }
                    LeaderboardGroup::CacheRate => {
                        let hit = bucket
                            .dist
                            .get("cache_hit_pct")
                            .map_or(0.0, |d| d.mean / 100.0);
                        (hit, bucket.requests)
                    }
                };
                LeaderboardRow {
                    name: bucket.key.clone(),
                    requests: bucket.requests,
                    turns: bucket.turns,
                    input_tokens: bucket.input_tokens,
                    output_tokens: bucket.output_tokens,
                    input_samples: samples_of("input"),
                    output_samples: samples_of("output"),
                    cost_usd: bucket.cost_usd,
                    metric_value,
                    metric_samples,
                }
            })
            .collect();
        Self::ranked(rows, group, subject)
    }

    /// Sorts and caps the rows of one ranking.
    pub(crate) fn ranked(
        mut rows: Vec<LeaderboardRow>,
        group: LeaderboardGroup,
        subject: LeaderboardSubject,
    ) -> Self {
        rows.sort_by(|left, right| {
            let order = match group {
                LeaderboardGroup::Usage if subject == LeaderboardSubject::Session => {
                    right.total_tokens().cmp(&left.total_tokens())
                }
                LeaderboardGroup::Usage => right.requests.cmp(&left.requests),
                LeaderboardGroup::Cost => right
                    .cost_usd
                    .total_cmp(&left.cost_usd)
                    .then_with(|| right.requests.cmp(&left.requests)),
                LeaderboardGroup::Input
                | LeaderboardGroup::Output
                | LeaderboardGroup::CacheRate => right.metric_value.total_cmp(&left.metric_value),
                LeaderboardGroup::Latency
                | LeaderboardGroup::FirstOutput
                | LeaderboardGroup::FirstText => {
                    match (left.metric_samples == 0, right.metric_samples == 0) {
                        (true, false) => std::cmp::Ordering::Greater,
                        (false, true) => std::cmp::Ordering::Less,
                        _ => left.metric_value.total_cmp(&right.metric_value),
                    }
                }
            };
            order.then_with(|| left.name.cmp(&right.name))
        });
        rows.truncate(10);
        Self {
            group,
            subject,
            rows,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/leaderboard.rs"]
mod tests;
