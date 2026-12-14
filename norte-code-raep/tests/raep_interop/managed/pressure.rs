//! A stalled application reader, not a saturated socket. One short turn per
//! stream stays inside the normal managed replay policy; no transport tuning.
use super::{
    AttachAccess, AttachMode, AttachRequest, Attachment, Binding, Connection, Content, ContentPart,
    DiscoverRequest, Endpoint, Event, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, Frame, InvocationId, Message, MessageAssembler,
    MessageId, PROMPT, REPLY, Request, Response, Result, ScriptedModel, SessionTarget,
    SubmitRequest, TOKEN, call, confirm, connect, host, isolated, request, storage, submit,
    until_terminal,
};
use norte_code_core::directory::DirectoryBackend;
use std::{net::Ipv4Addr, num::NonZeroUsize, path::Path, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

const SLOW: &str = "Name a café drink.";

#[tokio::test]
async fn managed_unread_websocket_does_not_block_an_independent_http_turn() -> Result<()> {
    isolated(run).await
}

async fn run(base: &Path) -> Result<()> {
    let storage = storage::open(storage::Backend::Sqlite, Some(base)).await?;
    let directory = storage.directory.clone();
    let script = ScriptedModel::new(norte_testing::model("test/scripted"));
    // The two scratch titles can interleave with the real turns.
    let model = Arc::new((0..4).fold(script, |s, _| s.turn_text(REPLY)));
    let (runtime, config) = host(
        storage.store.clone(),
        storage.blobs.clone(),
        directory.clone(),
        model.clone(),
    )
    .await?;
    let config = Arc::try_unwrap(config).map_err(|_| "shared fixture config")?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let endpoint = Endpoint::new(&format!("http://{}", listener.local_addr()?), TOKEN)?;
    let app = crate::local::managed_router(&listener, &runtime, config, storage).await?;
    let (stop, shutdown) = oneshot::channel();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = shutdown.await;
    });
    let witness = async {
        let result = exercise(&endpoint, directory.as_ref()).await;
        let _ = stop.send(());
        result
    };
    let (listener_result, result) = tokio::join!(server.into_future(), Box::pin(witness));
    listener_result?;
    runtime.service.shutdown().await?;
    result?;
    verify_requests(&model)
}

async fn create(client: &mut Connection) -> Result<Attachment> {
    let Response::Discovery(catalog) = call(client, Request::Discover(DiscoverRequest {})).await?
    else {
        return Err("missing discovery".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected exactly one test agent".into());
    };
    let attach = AttachRequest {
        target: SessionTarget::Create(agent.id.clone()),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    };
    let Response::Attached(binding) = call(client, Request::Attach(attach)).await? else {
        return Err("expected managed create".into());
    };
    assert_eq!(binding.mode, AttachMode::Controller);
    assert_eq!(binding.high_water, None);
    Ok(binding)
}

async fn exercise(endpoint: &Endpoint, directory: &dyn DirectoryBackend) -> Result<()> {
    let mut slow = connect(endpoint, Binding::WebSocket).await?;
    let a = create(&mut slow).await?;
    let mut fast = connect(endpoint, Binding::HttpSse).await?;
    let b = create(&mut fast).await?;
    assert_ne!(a.session, b.session);
    assert_ne!(a.stream, b.stream);
    let input = SubmitRequest {
        attachment: a.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text(SLOW.into())])?,
        },
    };
    let id = slow.send(request(Request::Submit(input))).await?;
    // Wait for an actual commit, not a sleep or a successful write to the socket.
    // No receive, confirm_processed, or ACK on A until B has settled and closed.
    timeout(Duration::from_secs(15), async {
        loop {
            if directory.sessions().await?.iter().any(|row| {
                row.key == a.session.as_str()
                    && row.stats.as_ref().is_some_and(|s| {
                        s.turn_boundaries.len() == 1 && s.pending_terminal_turn.is_none()
                    })
            }) {
                return Result::Ok(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    let other = timeout(Duration::from_secs(15), submit(&mut fast, &b)).await??;
    assert_eq!(fast.cursor().ok_or("missing B cursor")?.stream, b.stream);
    fast.shutdown().await?;
    assert_eq!(slow.cursor(), None);
    let mut output = MessageAssembler::new(
        &a,
        None,
        NonZeroUsize::MIN,
        NonZeroUsize::new(16_384).ok_or("empty limit")?,
    );
    let (terminal, reply) = until_terminal(&mut slow, &id, &mut output).await?;
    let Frame::Event(event) = &terminal.frame else {
        return Err("missing A terminal".into());
    };
    assert_eq!(event.header.metadata.position.stream, a.stream);
    assert!(matches!(
        &event.message,
        Event::Execution(ExecutionObservationPayload {
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Completed { .. },
            }),
            ..
        })
    ));
    confirm(&mut slow, &terminal).await?;
    slow.shutdown().await?;
    assert_ne!(reply, other);
    let rows = directory.sessions().await?;
    assert_eq!(rows.len(), 2);
    for (session, message) in [(a.session, reply), (b.session, other)] {
        let row = rows
            .iter()
            .find(|r| r.key == session.as_str())
            .ok_or("missing root")?;
        let stats = row.stats.as_ref().ok_or("missing stats")?;
        let [turn] = stats.turn_boundaries.as_slice() else {
            return Err("expected one committed boundary per root".into());
        };
        assert_eq!(stats.pending_terminal_turn, None);
        assert_eq!(
            turn.head.ok_or("missing head")?.to_string(),
            message.as_str()
        );
    }
    Ok(())
}

fn verify_requests(model: &ScriptedModel) -> Result<()> {
    let title = include_str!("../../../../norte-code-prompts/prompts/session_title.md");
    let mut prompts = Vec::new();
    let mut titles = Vec::new();
    for request in &model.requests() {
        assert_eq!(request.tools, [] as [norte::ToolSpec; 0]);
        let mut users = request
            .messages
            .iter()
            .filter(|m| m.role == norte::Role::User);
        let input = users.next().ok_or("missing user message")?.text();
        assert!(users.next().is_none());
        if request
            .messages
            .iter()
            .any(|m| m.role == norte::Role::System && m.text().trim() == title.trim())
        {
            titles.push(input);
        } else {
            prompts.push(input);
        }
    }
    assert_eq!(prompts, [SLOW, PROMPT]);
    let mut expected =
        [SLOW, PROMPT].map(|p| format!("<first_user_message>\n{p}\n</first_user_message>"));
    titles.sort_unstable();
    expected.sort_unstable();
    assert_eq!(titles, expected);
    Ok(())
}
