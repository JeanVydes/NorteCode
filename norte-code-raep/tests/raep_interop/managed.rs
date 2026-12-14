//! The managed SQLite router creates its own session. No provisioned root,
//! process configuration, real provider, or private host action is used.
use super::{
    TOKEN, check_directory,
    consumer::{
        Binding, Connection, PROMPT, REPLY, Result, answer, confirm, connect, request,
        until_terminal,
    },
    host, storage,
};
use norte_code_wire::usage::{SESSION_USAGE_OPERATION, SESSION_USAGE_VERSION};
mod access;
mod expired;
mod pressure;
mod reads;
mod windows;
#[cfg(target_os = "linux")]
mod workspace_scope;
use norte_testing::ScriptedModel;
use raep_client::MessageAssembler;
use raep_net::Endpoint;
use raep_types_v2::{
    AttachAccess, AttachMode, AttachRequest, Attachment, Content, ContentPart, DiscoverRequest,
    Event, ExecutionLifecycle, ExecutionObservation, ExecutionObservationPayload, ExecutionOutcome,
    Frame, InvocationId, Message, MessageId, OperationContractId, Request, Response, SessionId,
    SessionTarget, SubmitRequest,
};
use reads::{history, jobs, usage};
use std::{net::Ipv4Addr, num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

const OTHER: &str = "another-local-test-token";

#[tokio::test]
async fn managed_http_create_submit_and_read_one_complete_turn() -> Result<()> {
    isolated(async |path| exercise(path, Scenario::Single(Binding::HttpSse)).await).await
}

#[tokio::test]
async fn managed_websocket_create_submit_and_read_one_complete_turn() -> Result<()> {
    isolated(async |path| exercise(path, Scenario::Single(Binding::WebSocket)).await).await
}

#[tokio::test]
async fn managed_committed_terminals_release_windows_without_repeating_inference() -> Result<()> {
    isolated(async |path| exercise(path, Scenario::Windows).await).await
}

#[derive(Clone, Copy)]
enum Scenario {
    Single(Binding),
    Windows,
}

const TURNS: usize = 33;

async fn isolated(test: impl AsyncFnOnce(&std::path::Path) -> Result<()>) -> Result<()> {
    let path = std::env::temp_dir()
        .canonicalize()?
        .join(format!("nc-managed-{}", uuid::Uuid::new_v4()));
    let mut dir = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir.create(&path)?;
    let outcome = timeout(Duration::from_secs(90), Box::pin(test(&path))).await;
    std::fs::remove_dir_all(path)?;
    outcome?
}

async fn exercise(path: &std::path::Path, scenario: Scenario) -> Result<()> {
    let storage = storage::open(storage::Backend::Sqlite, Some(path)).await?;
    let directory = storage.directory.clone();
    let uploads = storage.uploads.clone();
    let script = ScriptedModel::new(norte_testing::model("test/scripted"));
    let model = Arc::new(match scenario {
        Scenario::Single(_) => script.turn_text(REPLY).turn_text("Warm drinks"),
        // The auto-title can race the second turn; classify by request contents
        // below, never by the order in which the provider receives them.
        Scenario::Windows => (0..=TURNS).fold(script, |s, _| s.turn_text(REPLY)),
    });
    let (runtime, config) = host(
        storage.store.clone(),
        storage.blobs.clone(),
        directory.clone(),
        model.clone(),
    )
    .await?;
    let mut config = Arc::try_unwrap(config).map_err(|_| "shared fixture config")?;
    config
        .auth_principals
        .insert(OTHER.into(), "second-owner".into());
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let app = crate::local::managed_router(&listener, &runtime, config, storage).await?;
    let (stop, shutdown) = oneshot::channel();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = shutdown.await;
    });
    let witness = async {
        let result = match scenario {
            Scenario::Single(binding) => Box::pin(converse(&origin, &model, binding))
                .await
                .map(|(session, reply)| (session, Some(reply))),
            Scenario::Windows => Box::pin(windows::run(&origin))
                .await
                .map(|session| (session, None)),
        };
        let _ = stop.send(());
        result
    };
    let (network, result) = tokio::join!(server.into_future(), Box::pin(witness));
    network?;
    runtime.service.shutdown().await?;
    let (session, reply) = result?;
    assert_eq!(
        uploads.session_owner(session.as_str()).await?.as_deref(),
        Some("test-owner")
    );
    if let Some(reply) = reply {
        check_inferences(&model)?;
        return check_directory(directory.as_ref(), &session, &reply).await;
    }
    drop(uploads);
    drop(directory);
    drop(runtime);
    windows::verify(path, &session, &model).await
}

// A managed Create has no title. Unlike a provisioned root it also schedules
// a scratch title turn on first commit. Never classify by request order.
fn check_inferences(model: &ScriptedModel) -> Result<()> {
    let wrapped = format!("<first_user_message>\n{PROMPT}\n</first_user_message>");
    let title_prompt = include_str!("../../../norte-code-prompts/prompts/session_title.md");
    let mut interactive = 0usize;
    let mut titles = 0usize;
    for request in &model.requests() {
        let mut users = request
            .messages
            .iter()
            .filter(|m| m.role == norte::Role::User);
        let input = users.next().ok_or("missing user input")?.text();
        assert!(users.next().is_none());
        assert_eq!(request.tools, [] as [norte::ToolSpec; 0]);
        let is_title = request
            .messages
            .iter()
            .any(|m| m.role == norte::Role::System && m.text().trim() == title_prompt.trim());
        if is_title {
            assert_eq!(input, wrapped);
            titles = titles.saturating_add(1);
        } else {
            assert_eq!(input, PROMPT);
            interactive = interactive.saturating_add(1);
        }
    }
    assert_eq!(
        (interactive, titles),
        (1, 1),
        "unexpected interactive/title inference counts"
    );
    Ok(())
}

async fn call(client: &mut Connection, message: Request) -> Result<Response> {
    let id = client.send(request(message)).await?;
    let item = client
        .receive_selectable()
        .await?
        .ok_or("missing response")?;
    answer(item, &id)
}

async fn converse(
    origin: &str,
    model: &ScriptedModel,
    carrier: Binding,
) -> Result<(SessionId, MessageId)> {
    let mut client = connect(&Endpoint::new(origin, TOKEN)?, carrier).await?;
    let Response::Discovery(catalog) =
        call(&mut client, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("expected discovery".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected one visible agent".into());
    };
    assert_eq!(agent.id.as_str(), "norte-code");
    let contract = catalog
        .operations
        .iter()
        .find(|op| op.id.name.as_str() == "norte.history.page" && op.id.version.as_str() == "1")
        .ok_or("missing history operation")?
        .id
        .clone();
    let jobs_contract = catalog
        .operations
        .iter()
        .find(|op| op.id.name.as_str() == "norte.jobs.list" && op.id.version.as_str() == "1")
        .ok_or("missing jobs operation")?
        .id
        .clone();
    let usage_contract = catalog
        .operations
        .iter()
        .find(|op| {
            op.id.name.as_str() == SESSION_USAGE_OPERATION
                && op.id.version.as_str() == SESSION_USAGE_VERSION
        })
        .ok_or("missing session usage operation")?
        .id
        .clone();
    let create = AttachRequest {
        access: AttachAccess::AcquireController,
        target: SessionTarget::Create(agent.id.clone()),
        invocation: InvocationId::generate(),
        after: None,
    };
    let Response::Attached(binding) = call(&mut client, Request::Attach(create)).await? else {
        return Err("create did not return an attachment".into());
    };
    assert_eq!(binding.mode, AttachMode::Controller);
    assert!(binding.high_water.is_none());
    // An observer does not compete with the controller lease. Denial must
    // therefore not depend on the caller requesting a busy controller slot.
    let mut other = connect(&Endpoint::new(origin, OTHER)?, carrier).await?;
    let observe = AttachRequest {
        access: AttachAccess::Observe,
        target: SessionTarget::Existing(binding.session.clone()),
        invocation: InvocationId::generate(),
        after: None,
    };
    assert!(matches!(
        call(&mut other, Request::Attach(observe)).await?,
        Response::Rejected(_)
    ));
    other.shutdown().await?;
    check_session_info(origin, &binding.session, carrier).await?;
    assert!(model.requests().is_empty());
    let reply = submit(&mut client, &binding).await?;
    history(&mut client, &binding, contract).await?;
    jobs(&mut client, &binding, jobs_contract).await?;
    usage(&mut client, &binding, usage_contract).await?;
    let confirmed = client.cursor().ok_or("missing terminal cursor")?;
    client.shutdown().await?;
    expired::verify(origin, carrier, &binding.session, confirmed).await?;
    Ok((binding.session, reply))
}

async fn check_session_info(origin: &str, session: &SessionId, carrier: Binding) -> Result<()> {
    use norte_code_client::prompt::{self, session_info};
    let binding = match carrier {
        Binding::HttpSse => prompt::Binding::HttpSse,
        Binding::WebSocket => prompt::Binding::WebSocket,
    };
    let owner = Endpoint::new(origin, TOKEN)?;
    let info = session_info(&owner, binding, session).await?;
    assert_eq!(info.session.as_str(), session.as_str());
    assert_eq!(info.provider.as_deref(), Some("test"));
    assert_eq!(info.model.as_deref(), Some("scripted"));
    assert_eq!(info.reasoning, None);
    let outsider = Endpoint::new(origin, OTHER)?;
    assert!(session_info(&outsider, binding, session).await.is_err());
    Ok(())
}

async fn submit(client: &mut Connection, binding: &Attachment) -> Result<MessageId> {
    let mut output = MessageAssembler::new(
        binding,
        None,
        NonZeroUsize::MIN,
        NonZeroUsize::new(16_384).ok_or("empty limit")?,
    );
    let submit = SubmitRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text(PROMPT.into())])?,
        },
    };
    let id = client.send(request(Request::Submit(submit))).await?;
    let (terminal, reply) = until_terminal(client, &id, &mut output).await?;
    let Frame::Event(event) = &terminal.frame else {
        return Err("expected terminal event".into());
    };
    assert!(matches!(
        &event.message,
        Event::Execution(ExecutionObservationPayload {
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Completed { .. },
            }),
            ..
        })
    ));
    confirm(client, &terminal).await?;
    Ok(reply)
}
