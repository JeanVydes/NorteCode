//! Real host supervisor + selected Anthropic adapter over isolated loopback.
use super::*;
use norte::{GenerationSupport, Modality, StreamingGranularity, SupportedParam};
use norte_code_wire::catalog::AuthKind;
use norte_testing::files_server::{Answer, Server};
use std::sync::atomic::{AtomicBool, Ordering};

type ErrBox = Box<dyn std::error::Error>;
const RAW: &str = "visible correlated original tool result; not a whole transcript";
fn sse() -> Answer {
    let mut answer = Answer::status("200 OK").with_header("content-type", "text/event-stream");
    answer.body=[
        r#"{"type":"message_start","message":{"usage":{"input_tokens":4}}}"#,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"text"}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"brief"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
        r#"{"type":"message_stop"}"#,
    ].map(|d|format!("data: {d}\n\n")).concat().into_bytes();
    answer
}

struct Prepared {
    s: Arc<Service>,
    key: SessionKey,
    epoch: Uuid,
    owner: PluginId,
    budget: crate::service::ApprovedSummaryBudget,
    original: Vec<Message>,
    spec: ModelSpec,
    graph: SessionId,
}
async fn fixture(base: &str) -> Result<Prepared, ErrBox> {
    let mut m = spec("scripted");
    m.endpoint = base.to_owned();
    m.schema = WireSchema::Anthropic;
    m.auth = Some(AuthKind::Disabled);
    m.api_key = ApiKey::new("");
    m.capabilities = GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .streaming(StreamingGranularity::Delta)
        .max_output(8)
        .max_context(12)
        .generation(
            GenerationSupport::builder()
                .supported(SupportedParam::MaxOutputTokens)
                .build(),
        )
        .build()?;
    let owner = PluginId::new("context-compaction");
    let epoch = Uuid::new_v4();
    let mut cfg = config();
    cfg.plugins
        .entry(owner.clone())
        .or_default()
        .capabilities
        .extend([
            PluginCapability::RequestBudgetedSummary,
            PluginCapability::ReadContext,
            PluginCapability::ReadHistory,
            PluginCapability::PrepareContext,
            PluginCapability::ActivateContext,
        ]);
    let s = Arc::new(Service::new(
        cfg,
        catalog(),
        Some(m.clone()),
        Arc::new(crate::provider::VendorModels),
        Arc::new(InMemoryStore::new()),
        Arc::new(InMemoryBlobStore::new()),
        "system",
    )?);
    let key = s.start_session(None).await?;
    let (graph, _, _) = s.require_record(&key)?;
    let engine = s.engine(&m, Some(&key))?;
    let call = CallId::new();
    engine
        .append_history(
            graph,
            vec![
                Message::user("private excluded user marker"),
                Message::new(
                    Role::Assistant,
                    vec![norte::Part::ToolCall(norte::ToolCallPart {
                        call_id: call,
                        name: ToolName::new("read")?,
                        arguments: serde_json::json!({}),
                        continuity: None,
                    })],
                ),
                Message::tool(vec![norte::ToolResultPart::text(call, RAW)]),
            ],
        )
        .await?;
    let original = engine.history(graph).await?;
    let snap = s.context_snapshot(&key, &owner, epoch).await?;
    let id = snap
        .editable
        .keys()
        .next()
        .ok_or("no canonical tool coordinate")?;
    let offer = s
        .offer_summary_approval(&key, &owner, epoch, 12, 8)?
        .bind_source(id, || Some(()))
        .await?;
    assert_eq!(offer.source_id(), Some(id.as_str()));
    Ok(Prepared {
        s,
        key,
        epoch,
        owner,
        budget: offer.confirm()?,
        original,
        spec: m,
        graph,
    })
}

#[tokio::test]
async fn two_requests_prepare_one_slot_and_explicit_apply_preserves_history() -> Result<(), ErrBox>
{
    let server = Server::start(vec![Answer::json(r#"{"input_tokens":4}"#), sse()]);
    let Prepared {
        s,
        key,
        epoch,
        owner,
        budget,
        original,
        spec,
        graph,
    } = fixture(&server.base).await?;
    let ticket = budget.start(Arc::new(|| Some(())))?;
    let revision = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if let Some(r) = s
                .activate_context_candidate(
                    &key,
                    &owner,
                    epoch,
                    ticket,
                    || Ok(()),
                    Arc::new(|| Some(())),
                )
                .await?
            {
                return Ok::<u64, ExtensionError>(r);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    assert_eq!(revision, 1);
    let engine = s.engine(&spec, Some(&key))?;
    assert_eq!(engine.history(graph).await?, original);
    let projection = s
        .sessions
        .read(&key, |r| r.durable.active_projection.clone())
        .flatten()
        .ok_or("missing activation")?;
    let [edit] = projection.edits.as_slice() else {
        return Err("expected exactly one edit".into());
    };
    assert_eq!(edit.replacement, "brief");
    let recorded = server.recorded();
    let [count, generate] = recorded.as_slice() else {
        return Err("expected exactly two requests".into());
    };
    assert_eq!(
        (count.path(), generate.path()),
        ("/messages/count_tokens", "/messages")
    );
    for request in recorded {
        let body = request.body_text();
        assert!(body.contains(RAW));
        assert!(!body.contains("private excluded user marker"));
    }
    Ok(())
}

#[tokio::test]
async fn revoke_while_generation_http_open_is_pending_has_no_checkpoint() -> Result<(), ErrBox> {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    let server = std::net::TcpListener::bind("127.0.0.1:0")?;
    let base = format!("http://{}", server.local_addr()?);
    let (opening, wait) = tokio::sync::oneshot::channel();
    let (release, stop) = std::sync::mpsc::channel::<()>();
    let worker = std::thread::spawn(move || -> std::io::Result<()> {
        for step in 0..2 {
            let (mut socket, _) = server.accept()?;
            socket.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut reader = BufReader::new(&socket);
            let mut size = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    size = v.trim().parse::<usize>().unwrap_or(0);
                }
            }
            let mut bytes = vec![0; size.min(16384)];
            reader.read_exact(&mut bytes)?;
            drop(reader);
            if step == 0 {
                let body = r#"{"input_tokens":4}"#;
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                )?;
                socket.flush()?;
            } else {
                let _ = opening.send(());
                let _ = stop.recv_timeout(Duration::from_secs(4));
                return Ok(());
            }
        }
        Ok(())
    });
    let Prepared {
        s,
        key,
        epoch,
        owner,
        budget,
        original,
        spec,
        graph,
    } = fixture(&base).await?;
    let active = Arc::new(AtomicBool::new(true));
    let live = active.clone();
    let ticket = budget.start(Arc::new(move || live.load(Ordering::SeqCst).then_some(())))?;
    tokio::time::timeout(Duration::from_secs(3), wait).await??;
    active.store(false, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(3), async {
        while s.jobs.any_running(graph) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert!(
        s.activate_context_candidate(
            &key,
            &owner,
            epoch,
            ticket,
            || Ok(()),
            Arc::new(|| Some(()))
        )
        .await
        .is_err()
    );
    assert_eq!(s.engine(&spec, Some(&key))?.history(graph).await?, original);
    assert!(
        s.sessions
            .read(&key, |r| r.durable.active_projection.is_none())
            .unwrap_or(false)
    );
    drop(release);
    worker.join().map_err(|_| "fixture thread")??;
    Ok(())
}
