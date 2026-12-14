//! Return the authorized session's existing accounting counters. This is not
//! the host-wide telemetry report or an estimate from a pricing catalogue.
use super::{
    ExistingSessions, InvocationContext, InvocationOutcome, OperationDescriptor, OperationHandler,
    OperationSpec, ResourceRef, RuntimeError, RuntimeFuture,
};
use norte_code_wire::usage::{SessionUsageRequest, UsageTotal};

pub(super) struct Usage(pub(super) ExistingSessions, pub(super) OperationDescriptor);

impl OperationSpec for Usage {
    type Input = SessionUsageRequest;
    type Output = UsageTotal;

    fn descriptor(&self) -> OperationDescriptor {
        self.1.clone()
    }
}

impl OperationHandler for Usage {
    fn invoke<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        resource: &'a ResourceRef,
        _: SessionUsageRequest,
    ) -> RuntimeFuture<'a, InvocationOutcome<UsageTotal>> {
        Box::pin(async move {
            let key = self.0.read_key(ctx, resource).await?;
            let total = self
                .0
                .service
                .session_usage_total(&key)
                .ok_or(RuntimeError::NotFound)?;
            let total = visible(total)?;
            self.0.read_key(ctx, resource).await?;
            Ok(InvocationOutcome::Returned(total))
        })
    }
}

fn visible(mut total: UsageTotal) -> Result<UsageTotal, RuntimeError> {
    // The durable accumulator starts at zero, even if no attempt was priced.
    // Keep a reported zero and mixed-session subtotal distinct from an unknown.
    if let (Some(count), Some(unknown)) = (total.extra.requests, total.extra.unpriced_requests) {
        if unknown > count {
            return Err(invalid());
        }
        if count > 0 && unknown == count {
            total.cost = None;
        }
    }
    if total
        .cost
        .as_ref()
        .is_some_and(|cost| !cost.amount.is_finite() || cost.amount < 0.0)
    {
        return Err(invalid());
    }
    Ok(total)
}

fn invalid() -> RuntimeError {
    RuntimeError::Failed {
        message: "invalid session usage counters".into(),
        retryable: false,
    }
}

#[cfg(test)]
mod tests {
    use super::{SessionUsageRequest, UsageTotal, visible};
    use norte_code_wire::usage::{UsageCost, UsageExtra};

    #[test]
    fn session_selector_is_not_an_input() {
        assert!(serde_json::from_str::<SessionUsageRequest>("{}").is_ok());
        for input in [r#"{"session":"other"}"#, r#"{"global":true}"#] {
            assert!(serde_json::from_str::<SessionUsageRequest>(input).is_err());
        }
    }

    #[test]
    fn unpriced_is_not_free_and_mixed_usage_retains_the_subtotal() {
        let mut total = UsageTotal {
            extra: UsageExtra {
                requests: Some(2),
                unpriced_requests: Some(2),
            },
            cost: Some(UsageCost {
                amount: 0.0,
                currency: "USD".into(),
            }),
            input_tokens: Some(12),
            ..UsageTotal::default()
        };
        let unpriced = visible(total.clone()).expect("valid counters");
        assert!(unpriced.cost.is_none());
        assert_eq!(unpriced.extra, total.extra);
        assert_eq!(unpriced.input_tokens, Some(12));
        total.extra.unpriced_requests = Some(0);
        assert_eq!(visible(total.clone()).expect("free"), total);
        total.extra.unpriced_requests = Some(1);
        total.cost.as_mut().expect("subtotal").amount = 0.125;
        assert_eq!(visible(total.clone()).expect("partial"), total);
        total.extra.unpriced_requests = Some(3);
        assert!(visible(total).is_err());
    }
}
