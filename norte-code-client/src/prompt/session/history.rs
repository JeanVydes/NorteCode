//! Authorized session reads using one observation per request. No control acquisition.
use super::{
    Binding, Client, Endpoint, NetworkCarrier, PromptError, Request, Response, Result, SessionId,
    connect, descriptors, observe, query,
};
use norte_code_wire::usage::{
    SESSION_USAGE_OPERATION, SESSION_USAGE_VERSION, SessionUsageRequest, UsageTotal,
};
use norte_code_wire::{
    HISTORY_PAGE_OPERATION, HISTORY_PAGE_VERSION, HistoryPage, HistoryPageRequest,
    JOBS_LIST_OPERATION, JOBS_LIST_VERSION, SessionJobs, SessionJobsRequest,
};
use raep_types_v2::{
    CapabilitySet, Idempotency, InvocationId, InvocationMode, InvocationOutcome, InvokeRequest,
    OperationContractId, OperationDescriptor, ResourceKind, ResourceRef, Scope, SideEffect,
};

fn contract(
    operations: &[OperationDescriptor],
    (name, version): (&str, &str),
) -> Result<OperationContractId> {
    let mut entries = operations
        .iter()
        .filter(|op| op.id.name.as_str() == name && op.id.version.as_str() == version);
    let entry = entries.next().ok_or(PromptError::Attach)?;
    if entries.next().is_some()
        || entry.mode != InvocationMode::Immediate
        || entry.side_effect != SideEffect::ReadOnly
        || entry.idempotency != Idempotency::Natural
        || entry.scope != Scope::Extension(entry.id.name.clone())
        || entry.resources.as_slice() != [ResourceKind::Session]
        || entry.requires != CapabilitySet::new()
    {
        return Err(PromptError::Attach);
    }
    Ok(entry.id.clone())
}

/// Discover just the unambiguous immediate read contracts this client can invoke.
/// Visibility is not an authorization to read any particular session.
///
/// # Errors
/// Returns the correlated discovery failure if the peer cannot be queried.
pub async fn session_reads(
    endpoint: &Endpoint,
    binding: Binding,
) -> Result<Vec<OperationDescriptor>> {
    let mut entries = super::discover(endpoint, binding).await?.operations;
    let mut unique = std::collections::BTreeSet::new();
    let mut ambiguous = std::collections::BTreeSet::new();
    for entry in &entries {
        if !unique.insert(entry.id.clone()) {
            ambiguous.insert(entry.id.clone());
        }
    }
    entries.retain(|entry| {
        !ambiguous.contains(&entry.id)
            && contract(
                std::slice::from_ref(entry),
                (entry.id.name.as_str(), entry.id.version.as_str()),
            )
            .is_ok()
    });
    Ok(entries)
}

/// Read a session using a runtime-defined exact contract, observing without takeover.
/// The caller supplies the operation-specific DTO. Discovery and dispatch share one
/// authenticated connection; the operation is never resubmitted.
///
/// # Errors
/// Rejects missing, ambiguous, mutating or unsupported contracts, failed observer
/// attachments, rejected invocations and unrecognized response shapes.
pub async fn read_operation<T: serde::de::DeserializeOwned>(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
    operation: &OperationContractId,
    input: &impl serde::Serialize,
) -> Result<T> {
    read(
        endpoint,
        binding,
        session,
        None,
        (operation.name.as_str(), operation.version.as_str()),
        input,
    )
    .await
}

/// Obtain one complete page, preserving host-provided turn boundaries.
/// Pass the returned opaque `next` verbatim to read an older page.
///
/// # Errors
/// Requires a visible exact read-only contract, an observer binding for the
/// requested session and a typed synchronous result. Does not follow a cursor.
pub async fn history_page(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
    page: HistoryPageRequest,
) -> Result<HistoryPage> {
    history_at(endpoint, binding, session, page, None).await
}

pub(in crate::prompt) async fn history_at(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
    page: HistoryPageRequest,
    after: Option<raep_types_v2::StreamPosition>,
) -> Result<HistoryPage> {
    if !(1..=100).contains(&page.limit) || page.before_turn_id.as_deref() == Some("") {
        return Err(PromptError::Input);
    }
    let result: HistoryPage = read(
        endpoint,
        binding,
        session,
        after,
        (HISTORY_PAGE_OPERATION, HISTORY_PAGE_VERSION),
        &page,
    )
    .await?;
    if result.has_more != result.next.is_some()
        || result
            .next
            .as_ref()
            .is_some_and(|cursor| cursor.is_empty() || Some(cursor) == page.before_turn_id.as_ref())
    {
        return Err(PromptError::Attach);
    }
    Ok(result)
}

pub(in crate::prompt) async fn jobs_at(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
    request: SessionJobsRequest,
    after: Option<raep_types_v2::StreamPosition>,
) -> Result<SessionJobs> {
    if !(1..=100).contains(&request.limit) {
        return Err(PromptError::Input);
    }
    let result: SessionJobs = read(
        endpoint,
        binding,
        session,
        after,
        (JOBS_LIST_OPERATION, JOBS_LIST_VERSION),
        &request,
    )
    .await?;
    check_jobs(&result, request.limit)?;
    Ok(result)
}

fn check_jobs(snapshot: &SessionJobs, limit: u16) -> Result<()> {
    if snapshot.jobs.len() > usize::from(limit)
        || snapshot.jobs.iter().any(|job| job.id.trim().is_empty())
        || snapshot
            .jobs
            .iter()
            .zip(snapshot.jobs.iter().skip(1))
            .any(|(left, right)| left.id >= right.id)
    {
        return Err(PromptError::Attach);
    }
    Ok(())
}

pub(in crate::prompt) async fn usage_at(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
    after: Option<raep_types_v2::StreamPosition>,
) -> Result<UsageTotal> {
    let usage = read(
        endpoint,
        binding,
        session,
        after,
        (SESSION_USAGE_OPERATION, SESSION_USAGE_VERSION),
        &SessionUsageRequest {},
    )
    .await?;
    check_usage(&usage)?;
    Ok(usage)
}

fn check_usage(usage: &UsageTotal) -> Result<()> {
    if let (Some(total), Some(unpriced)) = (usage.extra.requests, usage.extra.unpriced_requests)
        && (unpriced > total || (total > 0 && total == unpriced && usage.cost.is_some()))
    {
        return Err(PromptError::Attach);
    }
    Ok(())
}

pub(in crate::prompt) async fn read<T: serde::de::DeserializeOwned>(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
    after: Option<raep_types_v2::StreamPosition>,
    operation: (&str, &str),
    input: &impl serde::Serialize,
) -> Result<T> {
    let mut client = connect(endpoint, binding).await?;
    let result = fetch(&mut client, session, after, operation, input).await;
    let _ = client.shutdown().await;
    result
}

async fn fetch<T: serde::de::DeserializeOwned>(
    client: &mut Client<NetworkCarrier>,
    session: &SessionId,
    after: Option<raep_types_v2::StreamPosition>,
    operation: (&str, &str),
    input: &impl serde::Serialize,
) -> Result<T> {
    let contract = contract(&descriptors(client).await?.operations, operation)?;
    let command = InvokeRequest {
        attachment: observe(client, session, after).await?,
        invocation: InvocationId::generate(),
        resource: ResourceRef::Session(session.clone()),
        contract,
        input: serde_json::to_value(input).map_err(|_| PromptError::Input)?,
    };
    let Response::Invoked(InvocationOutcome::Returned(value)) =
        query(client, Request::Invoke(command)).await?
    else {
        return Err(PromptError::Attach);
    };
    serde_json::from_value(value).map_err(|_| PromptError::Attach)
}

#[cfg(test)]
mod tests {
    use super::*;
    use norte_code_wire::{JobState, SessionJobStatus};

    #[test]
    fn usage_keeps_zero_prices_distinct_from_missing_prices() {
        use norte_code_wire::usage::{UsageCost, UsageExtra};
        assert_eq!(
            serde_json::to_value(SessionUsageRequest {}).unwrap(),
            serde_json::json!({})
        );
        let mut usage = UsageTotal {
            extra: UsageExtra {
                requests: Some(2),
                unpriced_requests: Some(2),
            },
            ..UsageTotal::default()
        };
        assert!(check_usage(&usage).is_ok());
        usage.cost = Some(UsageCost {
            amount: 0.0,
            currency: "USD".to_owned(),
        });
        assert!(check_usage(&usage).is_err());
        usage.extra.unpriced_requests = Some(1);
        assert!(check_usage(&usage).is_ok());
        usage.extra.unpriced_requests = Some(3);
        assert!(check_usage(&usage).is_err());
    }

    #[test]
    fn job_status_snapshots_are_bounded_and_strictly_ordered() {
        let snapshot = |ids: &[&str]| SessionJobs {
            jobs: ids
                .iter()
                .map(|id| SessionJobStatus {
                    id: (*id).to_owned(),
                    state: JobState::Running,
                })
                .collect(),
            has_more: true,
        };
        assert!(check_jobs(&snapshot(&["a", "b"]), 2).is_ok());
        assert!(check_jobs(&snapshot(&["a", "b"]), 1).is_err());
        for ids in [["a", "a"], ["b", "a"], ["", "b"]] {
            assert!(check_jobs(&snapshot(&ids), 2).is_err());
        }
    }
}
