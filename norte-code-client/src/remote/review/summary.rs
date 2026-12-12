//! One non-replayable review bound to its original interactive attachment.
use super::{ApprovalReview, ClientError, err, valid_id};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Serialize)]
struct Offer<'a> {
    action: &'a str,
    source_item_id: &'a str,
    max_total_tokens: u64,
    max_output_tokens: u64,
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
/// Linear interactive review: the opaque challenge cannot be formatted, cloned, or serialized.
pub struct SummaryReview<'a> {
    lease: &'a ApprovalReview,
    quote: Quote,
    deadline: Instant,
}
impl ApprovalReview {
    /// Request a private host quote. Never confirms or invokes a plugin action.
    /// # Errors
    /// Rejects invalid limits, a malformed or inconsistent quote, or a withdrawn controller.
    pub async fn offer_summary(
        &self,
        action: &str,
        source: &str,
        total: u64,
        output: u64,
    ) -> Result<SummaryReview<'_>, ClientError> {
        if !safe(source) || !safe(action) || output == 0 || output > total {
            return Err(err("invalid summary selection or limits"));
        }
        let started = Instant::now();
        let url = self
            .endpoint
            .join("summary-review")
            .map_err(|_| err("invalid private endpoint"))?;
        let res = self
            .http
            .post(url)
            .headers(self.headers.clone())
            .timeout(Duration::from_secs(5))
            .json(&Offer {
                action,
                source_item_id: source,
                max_total_tokens: total,
                max_output_tokens: output,
            })
            .send()
            .await
            .map_err(|_| err("summary offer unavailable"))?;
        if res.status() != reqwest::StatusCode::OK {
            return Err(err("summary offer refused"));
        }
        let bytes = crate::api::response::bounded_bytes(res, 8192)
            .await
            .map_err(|_| err("invalid summary offer"))?;
        let q: Quote = serde_json::from_slice(&bytes).map_err(|_| err("invalid summary offer"))?;
        let deadline = q.validate(source, total, output, started)?;
        Ok(SummaryReview {
            lease: self,
            quote: q,
            deadline,
        })
    }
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
    ) -> Result<Instant, ClientError> {
        let origin =
            reqwest::Url::parse(&self.origin).map_err(|_| err("invalid summary origin"))?;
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
            return Err(err("summary offer does not match selection"));
        }
        started
            .checked_add(Duration::from_millis(self.expires_in_ms.min(30_000)))
            .filter(|t| *t > Instant::now())
            .ok_or_else(|| err("summary offer expired"))
    }
}
impl SummaryReview<'_> {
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
    /// Confirm this reviewed offer once. Never retry uncertain delivery.
    /// # Errors
    /// Fails on expiry, stale controller, ambiguous delivery or invalid receipt.
    pub async fn confirm(self) -> Result<String, ClientError> {
        #[derive(Serialize)]
        struct Confirm<'a> {
            challenge: &'a str,
        }
        #[derive(Deserialize)]
        struct Receipt {
            ticket: String,
        }
        if self.remaining().is_zero() {
            return Err(err("summary offer expired"));
        }
        let url = self
            .lease
            .endpoint
            .join("summary-review/confirm")
            .map_err(|_| err("invalid summary endpoint"))?;
        let res = self
            .lease
            .http
            .post(url)
            .headers(self.lease.headers.clone())
            .timeout(Duration::from_secs(5))
            .json(&Confirm {
                challenge: &self.quote.challenge,
            })
            .send()
            .await
            .map_err(|_| err("summary confirmation uncertain; do not retry"))?;
        if res.status() != reqwest::StatusCode::ACCEPTED {
            return Err(err("summary confirmation refused"));
        }
        let bytes = crate::api::response::bounded_bytes(res, 1024)
            .await
            .map_err(|_| err("invalid summary receipt"))?;
        let receipt: Receipt =
            serde_json::from_slice(&bytes).map_err(|_| err("invalid summary receipt"))?;
        if !valid_id(&receipt.ticket) {
            return Err(err("invalid candidate identifier"));
        }
        Ok(receipt.ticket)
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
