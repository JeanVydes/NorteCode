//! The host builds a bounded allowlist, materializes only a nominated exact row, and checks the whole seed.
use crate::ServiceError;
use norte::{Message, Part, Role};
use norte_code_plugin_api::retention::{Candidate, RetentionPolicy};
use std::collections::HashSet;
use std::io::{Error, Write};

const MAX_CANDIDATES: usize = 64;
const MAX_ROW: usize = 2048;
const MAX_SEED: usize = 1024 * 1024;
fn reject(reason: &str) -> ServiceError {
    ServiceError::Compaction(format!("retention strategy: {reason}"))
}

/// Count actual encoded bytes with no proportional allocation; refuse the first oversized write.
struct Counter {
    bytes: usize,
    limit: usize,
}
impl Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(bytes.len())
            .filter(|n| *n <= self.limit)
            .ok_or_else(|| Error::other("retention byte ceiling"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn encoded(value: &impl serde::Serialize, limit: usize) -> Option<usize> {
    let mut counter = Counter { bytes: 0, limit };
    serde_json::to_writer(&mut counter, value).ok()?;
    Some(counter.bytes)
}

pub(super) fn nominate(
    policy: &dyn RetentionPolicy,
    history: &[Message],
    pins: &HashSet<usize>,
    suffix: usize,
    baseline: usize,
) -> Result<Option<usize>, ServiceError> {
    // Do not alter the surroundings of vendor-bound content. Existing replay/reconstruction policy remains authoritative.
    if history
        .iter()
        .flat_map(|m| &m.parts)
        .any(|part| match part {
            Part::Text(t) => t.continuity.is_some() || !t.citations.is_empty(),
            Part::ToolCall(call) => call.continuity.is_some(),
            Part::ToolResult(_) => crate::runtime::request_projection::editable(part).is_none(),
            _ => true,
        })
    {
        return Err(reject("protected provider continuity"));
    }
    let mut indices = Vec::new();
    let mut candidates = Vec::new();
    for (i, m) in history.iter().enumerate().take(suffix).skip(baseline) {
        let [Part::Text(text)] = m.parts.as_slice() else {
            continue;
        };
        if pins.contains(&i)
            || m.role != Role::User
            || m.origin.is_some()
            || m.cache.is_ephemeral()
            || text.continuity.is_some()
            || !text.citations.is_empty()
            || text.text.is_empty()
            || text.text.len() > MAX_ROW
        {
            continue;
        }
        let Some(bytes) = encoded(m, MAX_ROW).and_then(|n| u16::try_from(n).ok()) else {
            continue;
        };
        let ticket = u8::try_from(indices.len()).map_err(|_| reject("candidate limit"))?;
        indices.push(i);
        candidates.push(Candidate {
            ticket,
            encoded_bytes: bytes,
        });
        if indices.len() == MAX_CANDIDATES {
            break;
        }
    }
    policy
        .nominate(&candidates)
        .map(|t| {
            indices
                .get(usize::from(t))
                .copied()
                .ok_or_else(|| reject("unknown candidate ticket"))
        })
        .transpose()
}

/// No token count is fabricated. Cap actual bytes in addition to the normal host window/budget path.
/// Deliberately conservative for small declared model windows; unknown windows fail closed.
pub(super) fn check_seed(seed: &[Message], window: Option<u64>) -> Result<(), ServiceError> {
    let window = window
        .filter(|n| *n > 0)
        .ok_or_else(|| reject("unknown model window"))?;
    let cap = usize::try_from(window).unwrap_or(usize::MAX).min(MAX_SEED);
    encoded(&seed, cap).ok_or_else(|| reject("materialized seed exceeds host budget"))?;
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/unit/retention.rs"]
mod tests;
