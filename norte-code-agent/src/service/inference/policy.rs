//! Policies receive only facts. The host alone can admit a retry or settle a turn.
use super::{Service, SessionKey};
use norte_code_config::RetryConfig;
use norte_code_plugin_api::inference_policy::{
    CompletionDecision, CompletionInput, InferencePolicy, RecoveryDecision, RecoveryInput,
};
use std::{sync::Arc, time::Duration};
mod structured;

impl Service {
    fn inference_policies_for(&self, key: &SessionKey) -> Option<Vec<Arc<dyn InferencePolicy>>> {
        let Some(host) = self.plugin_configuration.get() else {
            return Some(Vec::new());
        };
        let profile = self.profile_for_session(key).ok()?;
        Some(host.inference_policies(&profile.plugins))
    }
    pub(in crate::service) fn admitted_retry(
        &self,
        key: &SessionKey,
        error: &norte::Error,
        config: &RetryConfig,
        used: u32,
    ) -> Option<(Duration, String)> {
        let (mut delay, reason) = super::super::mapping::retry_plan(error, config, used)?;
        let input = RecoveryInput {
            failure: error.provider_kind()?,
            used,
            limit: config.max_attempts,
            base: Duration::from_millis(config.backoff_ms),
            ceiling: Duration::from_millis(config.max_delay_ms),
            retry_after: error.retry_after(),
        };
        for policy in self.inference_policies_for(key)? {
            match policy.recover(input) {
                RecoveryDecision::Stop => return None,
                RecoveryDecision::RetryAfter(requested) => {
                    delay = delay.max(requested.min(input.ceiling));
                }
            }
        }
        Some((delay, reason))
    }
    pub(in crate::service) fn accepts_completion(
        &self,
        key: &SessionKey,
        message: &norte::Message,
    ) -> bool {
        let Some(policies) = self.inference_policies_for(key) else {
            return false;
        };
        if policies.is_empty() {
            return true;
        }
        let count = message
            .parts
            .iter()
            .filter_map(|p| match p {
                norte::domain::part::Part::Text(t) => Some(t.text.chars().count()),
                _ => None,
            })
            .fold(0usize, usize::saturating_add);
        let facts = std::cell::OnceCell::new();
        policies.into_iter().all(|p| {
            let structured_valid = p.structured_check().map(|check| {
                facts
                    .get_or_init(|| structured::NumericRecord::read(message))
                    .as_ref()
                    .is_some_and(|record| record.matches(check))
            });
            p.evaluate(CompletionInput {
                public_characters: count,
                structured_valid,
            }) == CompletionDecision::Accept
        })
    }
}

pub(super) fn select_model(
    current: &str,
    alternatives: &[String],
    policies: &[Arc<dyn InferencePolicy>],
    attempted: &std::collections::BTreeSet<String>,
) -> Result<Option<String>, crate::ServiceError> {
    use norte_code_plugin_api::inference_policy::{RouteCandidate, RoutingPoint};
    if alternatives.is_empty() || policies.is_empty() {
        return Ok(None);
    }
    let at = if attempted.is_empty() {
        RoutingPoint::Start
    } else {
        RoutingPoint::Fallback
    };
    let eligible: Vec<_> = std::iter::once(current)
        .chain(
            alternatives
                .iter()
                .map(String::as_str)
                .filter(|name| *name != current),
        )
        .map(|label| RouteCandidate {
            label,
            attempted: attempted.contains(label),
            cost: None,
        })
        .collect();
    for policy in policies {
        if let Some(index) = policy.route(at, &eligible) {
            let candidate = eligible
                .get(index)
                .filter(|route| !route.attempted)
                .ok_or_else(|| {
                    crate::ServiceError::Norte(norte::Error::InvalidInput(
                        "route is not an eligible model".into(),
                    ))
                })?;
            return Ok((candidate.label != current).then(|| candidate.label.to_owned()));
        }
    }
    Ok(None)
}
