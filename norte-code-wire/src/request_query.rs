//! Filtering, ordering and paging the request ledger.
//!
//! Every column of a request row can be filtered, the result can be ordered by
//! any of them, and it is paged with `limit` and `offset`. The words are the
//! ones a person types on the command line, so each filter names a column and a
//! match: an exact value, a `prefix`, a range, or `contains` for text.

use serde::{Deserialize, Serialize};

/// How a filter compares against a column.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    /// The column equals the value.
    Eq(String),
    /// The column starts with the value.
    Prefix(String),
    /// The column contains the value.
    Contains(String),
    /// The column is at least this value.
    Min(String),
    /// The column is at most this value.
    Max(String),
    /// The column is one of these values.
    In(Vec<String>),
    /// The column is null.
    Null,
    /// The column is not null.
    NotNull,
}

impl Match {
    /// Reads one `column=value` word.
    ///
    /// `value` may be `~text` for a contains, `text*` for a prefix,
    /// `>=n`/`<=n` for a range, `a|b` for one of several, or `null`/`!null`.
    #[must_use]
    pub fn parse(value: &str) -> Self {
        if value == "null" {
            return Self::Null;
        }
        if value == "!null" {
            return Self::NotNull;
        }
        if let Some(rest) = value.strip_prefix(">=") {
            return Self::Min(rest.to_owned());
        }
        if let Some(rest) = value.strip_prefix("<=") {
            return Self::Max(rest.to_owned());
        }
        if let Some(rest) = value.strip_prefix('~') {
            return Self::Contains(rest.to_owned());
        }
        if let Some(rest) = value.strip_suffix('*') {
            return Self::Prefix(rest.to_owned());
        }
        if value.contains('|') {
            return Self::In(value.split('|').map(str::to_owned).collect());
        }
        Self::Eq(value.to_owned())
    }
}

/// One filter: a column and how to match it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    /// The column, as the row names it.
    pub column: String,
    /// The comparison.
    pub match_: Match,
}

/// A column a query may name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Column {
    /// The name a query writes.
    pub name: &'static str,
    /// The SQL expression, for the columns that are not stored under their
    /// own name.
    pub sql: &'static str,
    /// Whether it holds a number, so a range compares numerically.
    pub numeric: bool,
}

/// Every column of a request row a query may filter or order by.
pub const COLUMNS: &[Column] = &[
    Column {
        name: "id",
        sql: "id",
        numeric: false,
    },
    Column {
        name: "session",
        sql: "session",
        numeric: false,
    },
    Column {
        name: "norte_session",
        sql: "norte_session",
        numeric: false,
    },
    Column {
        name: "turn",
        sql: "turn",
        numeric: true,
    },
    Column {
        name: "provider",
        sql: "provider",
        numeric: false,
    },
    Column {
        name: "model",
        sql: "model",
        numeric: false,
    },
    Column {
        name: "endpoint",
        sql: "endpoint",
        numeric: false,
    },
    Column {
        name: "started_at",
        sql: "started_at",
        numeric: false,
    },
    Column {
        name: "duration_ms",
        sql: "duration_ms",
        numeric: true,
    },
    Column {
        name: "first_token_ms",
        sql: "first_token_ms",
        numeric: true,
    },
    Column {
        name: "first_text_ms",
        sql: "first_text_ms",
        numeric: true,
    },
    Column {
        name: "last_token_ms",
        sql: "last_token_ms",
        numeric: true,
    },
    Column {
        name: "http_status",
        sql: "http_status",
        numeric: true,
    },
    Column {
        name: "retry_count",
        sql: "retry_count",
        numeric: true,
    },
    Column {
        name: "stream_chunk_count",
        sql: "stream_chunk_count",
        numeric: true,
    },
    Column {
        name: "max_inter_chunk_gap_ms",
        sql: "max_inter_chunk_gap_ms",
        numeric: true,
    },
    Column {
        name: "resolved_model",
        sql: "resolved_model",
        numeric: false,
    },
    Column {
        name: "input_tokens",
        sql: "input_tokens",
        numeric: true,
    },
    Column {
        name: "output_tokens",
        sql: "output_tokens",
        numeric: true,
    },
    Column {
        name: "reasoning_tokens",
        sql: "reasoning_tokens",
        numeric: true,
    },
    Column {
        name: "cache_read_tokens",
        sql: "cache_read_tokens",
        numeric: true,
    },
    Column {
        name: "cache_write_tokens",
        sql: "cache_write_tokens",
        numeric: true,
    },
    Column {
        name: "estimated_input_tokens",
        sql: "estimated_input_tokens",
        numeric: true,
    },
    Column {
        name: "cache_hit",
        sql: "cache_hit",
        numeric: true,
    },
    Column {
        name: "tool_calls",
        sql: "tool_calls",
        numeric: false,
    },
    Column {
        name: "reasoning",
        sql: "reasoning",
        numeric: false,
    },
    Column {
        name: "params",
        sql: "params",
        numeric: false,
    },
    Column {
        name: "extensions",
        sql: "extensions",
        numeric: false,
    },
    Column {
        name: "metadata",
        sql: "metadata",
        numeric: false,
    },
    Column {
        name: "cost_usd",
        sql: "cost_usd",
        numeric: true,
    },
    Column {
        name: "finish_reason",
        sql: "finish_reason",
        numeric: false,
    },
    Column {
        name: "status",
        sql: "status",
        numeric: false,
    },
    Column {
        name: "error",
        sql: "error",
        numeric: false,
    },
    Column {
        name: "error_kind",
        sql: "error_kind",
        numeric: false,
    },
    Column {
        name: "retry_after_ms",
        sql: "retry_after_ms",
        numeric: true,
    },
    Column {
        name: "sandbox",
        sql: "sandbox",
        numeric: true,
    },
    Column {
        name: "sandbox_network",
        sql: "sandbox_network",
        numeric: true,
    },
];

/// The column with this name.
#[must_use]
pub fn column(name: &str) -> Option<&'static Column> {
    COLUMNS.iter().find(|column| column.name == name)
}

/// One ordering: a column and whether it goes down.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Order {
    /// The column, as the row names it.
    pub column: String,
    /// True for descending, false for ascending.
    pub descending: bool,
}

impl Order {
    /// Reads `column` or `-column`.
    #[must_use]
    pub fn parse(word: &str) -> Self {
        match word.strip_prefix('-') {
            Some(column) => Self {
                column: column.to_owned(),
                descending: true,
            },
            None => Self {
                column: word.to_owned(),
                descending: false,
            },
        }
    }
}

/// What a request-ledger query asks for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestQuery {
    /// Every filter, combined with AND.
    #[serde(default)]
    pub filters: Vec<Filter>,
    /// The order, first to last; empty is oldest first.
    #[serde(default)]
    pub order: Vec<Order>,
    /// How many rows to return; `None` is every row.
    #[serde(default)]
    pub limit: Option<u64>,
    /// How many rows to skip.
    #[serde(default)]
    pub offset: Option<u64>,
}

/// A query naming a column that does not exist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownColumn {
    /// The name that was asked for.
    pub column: String,
    /// The names that exist.
    pub columns: String,
}

impl std::fmt::Display for UnknownColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "unknown column `{}`; the columns are: {}",
            self.column, self.columns
        )
    }
}

impl RequestQuery {
    /// Checks every column the query names.
    ///
    /// # Errors
    ///
    /// Returns [`UnknownColumn`] for the first name that is not a column.
    pub fn validate(&self) -> Result<(), UnknownColumn> {
        let names = COLUMNS
            .iter()
            .map(|column| column.name)
            .collect::<Vec<_>>()
            .join(", ");
        let check = |name: &str| {
            column(name).map(|_| ()).ok_or_else(|| UnknownColumn {
                column: name.to_owned(),
                columns: names.clone(),
            })
        };
        for filter in &self.filters {
            check(&filter.column)?;
        }
        for order in &self.order {
            check(&order.column)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/request_query.rs"]
mod tests;
