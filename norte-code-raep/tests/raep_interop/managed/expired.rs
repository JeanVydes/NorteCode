//! Once the only reader acknowledged the terminal, a new principal-equivalent
//! client cannot reconstruct that reader's state by reporting the server head.
use super::{
    AttachAccess, AttachMode, AttachRequest, Binding, Endpoint, InvocationId, Request, Response,
    Result, SessionId, SessionTarget, TOKEN, call, connect,
};
use norte_code_client::prompt::{self, PromptError};
use raep_types_v2::{ErrorCode, StandardErrorCode, StreamPosition};

pub(super) async fn verify(
    origin: &str,
    carrier: Binding,
    session: &SessionId,
    confirmed: StreamPosition,
) -> Result<()> {
    let endpoint = Endpoint::new(origin, TOKEN)?;
    let observe = |after| {
        Request::Attach(AttachRequest {
            access: AttachAccess::Observe,
            target: SessionTarget::Existing(session.clone()),
            invocation: InvocationId::generate(),
            after,
        })
    };
    // Observer access rules out a controller conflict. The managed call
    // helper checks request correlation before returning even a rejection.
    let mut fresh = connect(&endpoint, carrier).await?;
    assert_eq!(fresh.cursor(), None);
    let Response::Rejected(error) = call(&mut fresh, observe(None)).await? else {
        return Err("a new reader replayed an acknowledged, discarded prefix".into());
    };
    assert_eq!(
        error.code,
        ErrorCode::Standard(StandardErrorCode::ReplayUnavailable)
    );
    let gap = error.replay_gap.ok_or("missing authorized gap report")?;
    assert_eq!(gap.stream, confirmed.stream);
    assert_eq!(gap.earliest, None);
    assert_eq!(gap.high_water, Some(confirmed.sequence));
    assert_eq!(fresh.cursor(), None);
    fresh.shutdown().await?;

    // The product path must not submit, auto-retry, or leap to the reported
    // high-water mark. The caller counts exactly one user turn and one title.
    let binding = match carrier {
        Binding::HttpSse => prompt::Binding::HttpSse,
        Binding::WebSocket => prompt::Binding::WebSocket,
    };
    let result = prompt::existing_text_at(&endpoint, binding, session, "must not submit").await;
    assert_eq!(
        result,
        Err(PromptError::Rejected(ErrorCode::Standard(
            StandardErrorCode::ReplayUnavailable
        )))
    );

    // Only the original client's actual post-application cursor is used.
    let mut resumed = connect(&endpoint, carrier).await?;
    let Response::Attached(attached) = call(&mut resumed, observe(Some(confirmed.clone()))).await?
    else {
        return Err("valid independently confirmed cursor was refused".into());
    };
    assert_eq!(attached.mode, AttachMode::Observer);
    assert_eq!(&attached.session, session);
    assert_eq!(attached.stream, confirmed.stream);
    assert_eq!(resumed.cursor(), Some(confirmed));
    resumed.shutdown().await?;
    Ok(())
}
