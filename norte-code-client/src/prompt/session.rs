//! Session lifecycle and discovery use the same endpoint and correlation as text.
use super::{
    AttachAccess, AttachMode, AttachRequest, Binding, Client, InvocationId, MAX_FRAMES,
    MAX_PEER_FRAME, NetworkCarrier, PromptError, Request, Response, Result, SessionId,
    SessionTarget, WINDOW, next, request, response,
};
use raep_net::Endpoint;
use raep_types_v2::{
    AgentId, ClientId, DetachRequest, DiscoverRequest, DiscoveryResult, Negotiate,
};

async fn connect(endpoint: &Endpoint, binding: Binding) -> Result<Client<NetworkCarrier>> {
    let carrier = binding.open(endpoint).await.ok_or(PromptError::Attach)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![],
    };
    let mut client = Client::connect(carrier, offer, WINDOW)
        .await
        .map_err(|_| PromptError::Attach)?;
    if client.handshake().hello.limits.max_frame_bytes > MAX_PEER_FRAME {
        let _ = client.shutdown().await;
        return Err(PromptError::Attach);
    }
    Ok(client)
}

async fn call(client: &mut Client<NetworkCarrier>, message: Request) -> Result<Response> {
    let mut remaining = MAX_FRAMES;
    let id = client
        .send(request(message))
        .await
        .map_err(|_| PromptError::OutcomeUnknown)?;
    let item = next(client, &mut remaining)
        .await?
        .ok_or(PromptError::OutcomeUnknown)?;
    match response(item, &id)? {
        Response::Rejected(error) => Err(PromptError::Rejected(error.code)),
        value => Ok(value),
    }
}

async fn descriptors(client: &mut Client<NetworkCarrier>) -> Result<DiscoveryResult> {
    match call(client, Request::Discover(DiscoverRequest {})).await? {
        Response::Discovery(result) => Ok(result),
        _ => Err(PromptError::Attach),
    }
}

/// Discover only agents and contracts visible to this authenticated principal.
///
/// # Errors
/// Fails if the peer does not return a correlated discovery response.
pub async fn discover(endpoint: &Endpoint, binding: Binding) -> Result<DiscoveryResult> {
    let mut client = connect(endpoint, binding).await?;
    let result = descriptors(&mut client).await;
    let _ = client.shutdown().await;
    result
}

/// Validate an existing identifier without attaching, or create a fresh session.
/// The host orders visible agents with its default first. A fresh attachment
/// is released before returning; subsequent text acquires, never replaces.
///
/// # Errors
/// Never retries creation after a lost response. A session cannot be paired
/// with an agent override, and an omitted agent requires successful discovery.
pub async fn open_session(
    endpoint: &Endpoint,
    binding: Binding,
    agent: Option<&str>,
    session: Option<&str>,
) -> Result<SessionId> {
    if let Some(id) = session {
        if agent.is_some() {
            return Err(PromptError::Input);
        }
        return SessionId::new(id).map_err(|_| PromptError::Input);
    }
    let agent = agent
        .map(AgentId::new)
        .transpose()
        .map_err(|_| PromptError::Input)?;
    let mut client = connect(endpoint, binding).await?;
    let result = create(&mut client, agent).await;
    let _ = client.shutdown().await;
    result
}

async fn create(client: &mut Client<NetworkCarrier>, agent: Option<AgentId>) -> Result<SessionId> {
    let agent = match agent {
        Some(agent) => agent,
        None => {
            descriptors(client)
                .await?
                .agents
                .into_iter()
                .next()
                .ok_or(PromptError::Attach)?
                .id
        }
    };
    let request = AttachRequest {
        target: SessionTarget::Create(agent),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    };
    let Response::Attached(attached) = call(client, Request::Attach(request)).await? else {
        return Err(PromptError::OutcomeUnknown);
    };
    if attached.mode != AttachMode::Controller || attached.high_water.is_some() {
        return Err(PromptError::OutcomeUnknown);
    }
    let release = DetachRequest {
        attachment: attached.attachment.clone(),
    };
    match call(client, Request::Detach(release)).await {
        Ok(Response::Detached(id)) if id == attached.attachment => Ok(attached.session),
        _ => Err(PromptError::OutcomeUnknown),
    }
}

/// Fetch domain metadata without acquiring control or advancing the dialogue cursor.
///
/// # Errors
/// Rejects another binding, session, resource or content type. Any concurrent
/// observations on this independent reader are left unconfirmed.
pub async fn session_info(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
) -> Result<norte_code_wire::SessionInfo> {
    info_at(endpoint, binding, session, None).await
}

pub(super) async fn info_at(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
    after: Option<raep_types_v2::StreamPosition>,
) -> Result<norte_code_wire::SessionInfo> {
    let mut client = connect(endpoint, binding).await?;
    let result = read_session(&mut client, session, after).await;
    let _ = client.shutdown().await;
    result
}

async fn observe(
    client: &mut Client<NetworkCarrier>,
    session: &SessionId,
    after: Option<raep_types_v2::StreamPosition>,
) -> Result<raep_types_v2::AttachmentId> {
    let attach = AttachRequest {
        target: SessionTarget::Existing(session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: after.clone(),
    };
    let Response::Attached(attached) = call(client, Request::Attach(attach)).await? else {
        return Err(PromptError::Attach);
    };
    if attached.mode != AttachMode::Observer
        || &attached.session != session
        || client.cursor() != after
        || after.is_some_and(|p| p.stream != attached.stream)
    {
        return Err(PromptError::Attach);
    }
    Ok(attached.attachment)
}

// A separate observer reads one correlated reply. Never acknowledge replay on
// behalf of a dialogue, consume a second reader's cursor, or retry the request.
async fn query(client: &mut Client<NetworkCarrier>, command: Request) -> Result<Response> {
    let id = client
        .send(request(command))
        .await
        .map_err(|_| PromptError::Attach)?;
    let mut remaining = MAX_FRAMES;
    loop {
        let item = next(client, &mut remaining)
            .await?
            .ok_or(PromptError::Attach)?;
        if matches!(item.frame, raep_types_v2::Frame::Event(_)) {
            continue;
        }
        return match response(item, &id)? {
            Response::Rejected(reason) => Err(PromptError::Rejected(reason.code)),
            reply => Ok(reply),
        };
    }
}

async fn read_session(
    client: &mut Client<NetworkCarrier>,
    session: &SessionId,
    after: Option<raep_types_v2::StreamPosition>,
) -> Result<norte_code_wire::SessionInfo> {
    use raep_types_v2::{ContentPart, ResourceRef, ResourceRequest};
    let resource = ResourceRef::Session(session.clone());
    let command = ResourceRequest {
        attachment: observe(client, session, after).await?,
        resource: resource.clone(),
    };
    let Response::Resource(result) = query(client, Request::Resource(command)).await? else {
        return Err(PromptError::Attach);
    };
    if result.resource != resource {
        return Err(PromptError::Attach);
    }
    let [ContentPart::Structured(value)] = result.content.as_slice() else {
        return Err(PromptError::Attach);
    };
    let info: norte_code_wire::SessionInfo =
        serde_json::from_value(value.clone()).map_err(|_| PromptError::Attach)?;
    if info.session.as_str() != session.as_str() {
        return Err(PromptError::Attach);
    }
    Ok(info)
}

mod history;
pub(super) use history::{history_at, jobs_at, read as read_at, usage_at};
pub use history::{history_page, read_operation, session_reads};
