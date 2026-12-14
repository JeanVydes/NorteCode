//! Inert validation and presentation only. These types cannot grant controller
//! authority, replay submissions, accept a tool or execute a summary.
use serde::Deserialize;
use std::time::{Duration, Instant};

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Validate a private pending-invocation window after controller authorization.
/// # Errors
/// Reject oversized or duplicate invocation lists without disclosing arguments.
pub fn pending(bytes: &[u8]) -> Result<Vec<norte_code_wire::approval::Invocation>, &'static str> {
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("oversized private review list");
    }
    let rows: Vec<norte_code_wire::approval::Invocation> =
        serde_json::from_slice(bytes).map_err(|_| "invalid private review list")?;
    let mut ids = std::collections::BTreeSet::new();
    if rows.len() > 16 || rows.iter().any(|r| !valid_id(&r.id) || !ids.insert(&r.id)) {
        return Err("invalid private review window");
    }
    Ok(rows)
}

#[derive(Deserialize)]
struct Quote {
    challenge: String,
    owner: String,
    provider: String,
    model: String,
    origin: String,
    source_item_id: String,
    max_remote_counts: u8,
    max_generations: u8,
    max_total_tokens: u64,
    max_output_tokens: u64,
    expires_in_ms: u64,
}
fn safe(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
}
impl Quote {
    fn validate(
        &self,
        source: &str,
        total: u64,
        output: u64,
        started: Instant,
    ) -> Result<Instant, &'static str> {
        let origin = url::Url::parse(&self.origin).map_err(|_| "invalid summary origin")?;
        if !matches!(origin.scheme(), "http" | "https")
            || origin.origin().ascii_serialization() != self.origin
            || !valid_id(&self.challenge)
            || ![&self.owner, &self.model, &self.provider]
                .into_iter()
                .all(|s| safe(s))
            || self.max_remote_counts != 1
            || self.max_generations != 1
            || self.max_total_tokens != total
            || self.max_output_tokens != output
            || self.source_item_id != source
        {
            return Err("summary offer does not match selection");
        }
        started
            .checked_add(Duration::from_millis(self.expires_in_ms.min(30_000)))
            .filter(|t| *t > Instant::now())
            .ok_or("summary offer expired")
    }
}

/// A checked display quote, deliberately neither printable nor serializable.
pub struct SummaryReview {
    quote: Quote,
    deadline: Instant,
}
impl SummaryReview {
    /// Validate a host quote against the exact local selection and request start.
    /// # Errors
    /// Rejects mismatched limits, source, origin, identifiers and expired offers.
    pub fn validate(
        bytes: &[u8],
        source: &str,
        total: u64,
        output: u64,
        started: Instant,
    ) -> Result<Self, &'static str> {
        if bytes.len() > 8192
            || !safe(source)
            || output == 0
            || output > total
            || started > Instant::now()
        {
            return Err("invalid summary selection or limits");
        }
        let quote: Quote = serde_json::from_slice(bytes).map_err(|_| "invalid summary offer")?;
        let deadline = quote.validate(source, total, output, started)?;
        Ok(Self { quote, deadline })
    }
    /// Public display fields only. Callers must render external strings as inert terminal data.
    #[must_use]
    pub fn details(&self) -> Vec<String> {
        let q = &self.quote;
        vec![
            format!("Source item: {}", q.source_item_id),
            format!("Plugin: {}", q.owner),
            format!("Provider: {}", q.provider),
            format!("Model: {}", q.model),
            format!("Remote origin: {}", q.origin),
            "Remote operations: one token count, then at most one generation.".into(),
            format!("Total token ceiling: {} (includes output). Output ceiling: {}.",q.max_total_tokens,q.max_output_tokens),
            "This sends the selected tool result. Token limits are not a price quote. The candidate is not applied.".into(),
        ]
    }
    /// Local conservative expiry for the interactive wait.
    #[must_use]
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mismatched_source_limits_expired_and_non_origin_are_not_presentable() {
        let mut quote = Quote {
            challenge: "opaque".into(),
            owner: "plugin".into(),
            provider: "fixture".into(),
            model: "synthetic".into(),
            origin: "http://127.0.0.1:1".into(),
            source_item_id: "node:0".into(),
            max_remote_counts: 1,
            max_generations: 1,
            max_total_tokens: 32,
            max_output_tokens: 8,
            expires_in_ms: 5000,
        };
        let now = Instant::now();
        assert!(quote.validate("node:0", 32, 8, now).is_ok());
        assert!(quote.validate("node:1", 32, 8, now).is_err());
        assert!(quote.validate("node:0", 31, 8, now).is_err());
        assert!(quote.validate("node:0", 32, 7, now).is_err());
        quote.expires_in_ms = 0;
        assert!(quote.validate("node:0", 32, 8, now).is_err());
        quote.expires_in_ms = 1000;
        quote.origin = "https://user:pwd@example.invalid/path?key=secret".into();
        assert!(quote.validate("node:0", 32, 8, now).is_err());
    }
}
