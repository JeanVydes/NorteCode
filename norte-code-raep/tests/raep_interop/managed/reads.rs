//! The exact registered read contracts exercised over both managed carriers.
use super::{Attachment, Connection, OperationContractId, PROMPT, REPLY, Result, call};
use norte_code_wire::{
    HistoryPage, HistoryPageRequest, SessionJobs, SessionJobsRequest,
    usage::{SessionUsageRequest, UsageTotal},
};
use raep_types_v2::{
    InvocationId, InvocationOutcome, InvokeRequest, Request, ResourceRef, Response,
};

pub(super) async fn history(
    client: &mut Connection,
    binding: &Attachment,
    contract: OperationContractId,
) -> Result<()> {
    let invoke = |limit| {
        read_request(
            binding,
            &contract,
            HistoryPageRequest {
                before_turn_id: None,
                limit,
            },
        )
    };
    let cursor = client.cursor();
    let Response::Invoked(InvocationOutcome::Returned(value)) = call(client, invoke(1)?).await?
    else {
        return Err("missing history result".into());
    };
    let page: HistoryPage = serde_json::from_value(value)?;
    assert!(!page.has_more && !page.earlier_history_unavailable && page.next.is_none());
    let [input, output] = page.items.as_slice() else {
        return Err("limit split or duplicated the only turn".into());
    };
    assert_eq!(input.content, PROMPT);
    assert_eq!(output.content, REPLY);
    assert_ne!(input.id, output.id);
    assert!(input.turn_id.is_some());
    assert_eq!(input.turn_id, output.turn_id);
    assert!(matches!(
        call(client, invoke(101)?).await?,
        Response::Rejected(_)
    ));
    assert_eq!(client.cursor(), cursor);
    Ok(())
}

fn read_request(
    binding: &Attachment,
    contract: &OperationContractId,
    input: impl serde::Serialize,
) -> Result<Request> {
    Ok(Request::Invoke(InvokeRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        contract: contract.clone(),
        resource: ResourceRef::Session(binding.session.clone()),
        input: serde_json::to_value(input)?,
    }))
}

pub(super) async fn jobs(
    client: &mut Connection,
    binding: &Attachment,
    contract: OperationContractId,
) -> Result<()> {
    let invoke = |limit| read_request(binding, &contract, SessionJobsRequest { limit });
    let cursor = client.cursor().ok_or("missing confirmed terminal")?;
    let Response::Invoked(InvocationOutcome::Returned(value)) = call(client, invoke(1)?).await?
    else {
        return Err("missing jobs result".into());
    };
    let snapshot: SessionJobs = serde_json::from_value(value)?;
    assert!(snapshot.jobs.is_empty() && !snapshot.has_more);
    assert_eq!(client.cursor().as_ref(), Some(&cursor));
    for invalid in [0, 101] {
        assert!(matches!(
            call(client, invoke(invalid)?).await?,
            Response::Rejected(_)
        ));
        assert_eq!(client.cursor().as_ref(), Some(&cursor));
    }
    Ok(())
}

pub(super) async fn usage(
    client: &mut Connection,
    binding: &Attachment,
    contract: OperationContractId,
) -> Result<()> {
    let cursor = client.cursor().ok_or("missing confirmed terminal")?;
    let Request::Invoke(valid) = read_request(binding, &contract, SessionUsageRequest {})? else {
        return Err("expected usage invocation".into());
    };
    let Response::Invoked(InvocationOutcome::Returned(value)) =
        call(client, Request::Invoke(valid)).await?
    else {
        return Err("missing usage total".into());
    };
    let total: UsageTotal = serde_json::from_value(value)?;
    assert_eq!(total.extra.requests, Some(1));
    assert_eq!(total.extra.unpriced_requests, Some(1));
    assert!(total.cost.is_none(), "unpriced request is not a zero quote");
    let invalid = read_request(
        binding,
        &contract,
        serde_json::json!({ "session": "other" }),
    )?;
    assert!(matches!(
        call(client, invalid).await?,
        Response::Rejected(_)
    ));
    assert_eq!(client.cursor().as_ref(), Some(&cursor));
    Ok(())
}
