//! Poll the real SSE response body on demand: no dependency on TCP buffer sizes or sleeps.
use super::*;
use futures_util::StreamExt as _;

async fn open(app: &Router, session: &str, after: Option<u64>) -> Body {
    let mut req = Request::builder()
        .uri(format!("/raep/v1/sessions/{session}/events?mode=observer"))
        .header("accept", "text/event-stream");
    if let Some(cursor) = after {
        req = req.header("last-event-id", cursor.to_string());
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    response.into_body()
}

fn fixture() -> Arc<NorteCodeRaepHost> {
    let runtime = AgentRuntime::new(
        test_service(),
        std::collections::BTreeMap::from([("norte-code".to_owned(), named_profile("norte-code"))]),
        "norte-code",
    )
    .expect("runtime");
    Arc::new(
        NorteCodeRaepHost::new(
            runtime,
            HostConfig {
                replay_capacity: 16,
                ..HostConfig::default()
            },
            Arc::new(MemoryReplayJournal::new(256 * 1024)),
        )
        .expect("host"),
    )
}

async fn read_until(body: Body, stop: impl Fn(&Value) -> bool) -> Vec<Value> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut stream = body.into_data_stream();
        let mut seen = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.expect("body");
            for line in std::str::from_utf8(&chunk).expect("UTF-8").lines() {
                if let Some(data) = line.strip_prefix("data:") {
                    let frame: Value = serde_json::from_str(data.trim()).expect("envelope");
                    let done = stop(&frame);
                    seen.push(frame);
                    if done {
                        return seen;
                    }
                }
            }
        }
        panic!("stream ended before expected frame")
    })
    .await
    .expect("SSE endpoint stopped making progress")
}

#[tokio::test]
async fn slow_sse_observer_only_loses_its_own_session_and_can_replay() {
    let host = fixture();
    let app = router(host.clone());
    let quiet = create_session(&app).await;
    let busy = create_session(&app).await;
    let quiet_body = open(&app, &quiet, None).await;
    let busy_body = open(&app, &busy, None).await;
    let cursor = host
        .emit(&busy, StandardFrameType::Ack, json!({"fixture_start":true}))
        .await
        .expect("start")
        .seq
        .expect("cursor");
    // Leave BOTH response bodies completely unpolled. A global ring would evict both.
    let mut expected = Vec::new();
    for ordinal in 0..48u32 {
        let frame = host
            .emit(
                &busy,
                StandardFrameType::Ack,
                json!({"fixture_ordinal":ordinal}),
            )
            .await
            .expect("persisted");
        expected.push((json!(frame.id), frame.seq.expect("durable sequence")));
    }
    let marker = host
        .emit(
            &quiet,
            StandardFrameType::Ack,
            json!({"fixture_marker":true}),
        )
        .await
        .expect("marker");
    let observed = read_until(quiet_body, |f| f["id"] == json!(marker.id)).await;
    assert!(
        observed
            .iter()
            .all(|f| f["payload"]["code"] != "REPLAY_TRUNCATED" && f["session_id"] != busy)
    );
    let lagged = read_until(busy_body, |f| f["payload"]["code"] == "REPLAY_TRUNCATED").await;
    let gap = lagged.last().expect("gap");
    assert_eq!(gap["session_id"], busy);
    assert!(gap["seq"].is_null());
    assert!(
        gap["payload"]["details"]["lost"]
            .as_u64()
            .is_some_and(|count| count > 0)
    );
    let replay = read_until(open(&app, &busy, Some(cursor)).await, |f| {
        f["payload"]["fixture_ordinal"] == 47
    })
    .await;
    let actual: Vec<_> = replay
        .iter()
        .filter(|f| !f["payload"]["fixture_ordinal"].is_null())
        .map(|f| {
            assert_eq!(f["session_id"], busy);
            (f["id"].clone(), f["seq"].as_u64().expect("sequence"))
        })
        .collect();
    assert_eq!(actual, expected);
}
