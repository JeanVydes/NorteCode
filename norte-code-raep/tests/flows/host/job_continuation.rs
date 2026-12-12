//! A real detached shell job resumes an idle parent; its turn can be steered, reattached and cancelled.
use super::*;
use std::time::Duration;

fn command(session: &str, kind: StandardFrameType, body: Value) -> Envelope<Value> {
    let mut f = Envelope::new(standard(kind), body, 5);
    f.session_id = session.into();
    f
}

#[tokio::test]
async fn autonomous_job_turn_keeps_its_real_id_across_reattach_steer_queue_and_cancel() {
    Box::pin(tokio::time::timeout(Duration::from_secs(20), scenario()))
        .await
        .expect("local job and queued successor settle");
}

async fn scenario() {
    let (host, gate) = host_and_gate();
    host.service().install_subagent_runner();
    let drain = host.spawn_delegation_drain().expect("drain");
    let session = attach_session(&host).await;
    let (after, first_id, auto) = park_at_autonomous_tool(&host, &gate, &session).await;
    host.handle(command(
        &session,
        StandardFrameType::SessionDetach,
        json!({}),
    ))
    .await
    .expect("detach");
    let attached = host
        .handle(command(
            &session,
            StandardFrameType::SessionAttach,
            json!({"agent_id":"norte-code","resume_from_seq":after}),
        ))
        .await
        .expect("attach during autonomous turn");
    let snapshot = attached
        .iter()
        .find(|f| f.kind == standard(StandardFrameType::SessionAttached))
        .expect("snapshot");
    assert_eq!(snapshot.payload["active_turn"]["turn_id"], auto.as_str());
    let steer = host
        .handle(user_input(
            &session,
            "steer-label",
            6,
            json!({"prompt":"apply a steer","queue_policy":"steer"}),
        ))
        .await
        .expect("steer");
    assert!(
        steer
            .iter()
            .any(|f| f.kind == standard(StandardFrameType::UserInputAccepted))
    );
    let queue = host
        .handle(user_input(
            &session,
            "queued-after-job",
            7,
            json!({"prompt":"successor","queue_policy":"queue"}),
        ))
        .await
        .expect("queue");
    assert_eq!(queue[0].payload["position"], 1);
    let mut cancel = command(&session, StandardFrameType::CancelTurn, json!({}));
    cancel.turn_id = Some(first_id);
    assert!(matches!(
        host.handle(cancel.clone()).await,
        Err(HostError::TurnNotActive)
    ));
    cancel.id = FrameId::generate();
    cancel.turn_id = Some(auto.clone());
    let mut live = host.subscribe();
    host.handle(cancel).await.expect("cancel current public id");
    gate.release.notify_one();
    loop {
        let f = tokio::time::timeout(Duration::from_secs(5), live.recv())
            .await
            .expect("successor or terminal frame")
            .expect("live");
        if f.turn_id.as_ref().map(TurnId::as_str) == Some("queued-after-job")
            && f.payload["state"] == "COMPLETED"
        {
            break;
        }
    }
    let log = host
        .replay_after(&session, after)
        .await
        .expect("ordered replay")
        .frames;
    let seq = |id: &str, state: &str| {
        let matching: Vec<_> = log
            .iter()
            .filter(|r| {
                r.envelope.turn_id.as_ref().map(TurnId::as_str) == Some(id)
                    && r.envelope.payload["state"] == state
            })
            .collect();
        assert_eq!(matching.len(), 1, "{id}: {state}");
        matching[0].seq().expect("seq")
    };
    assert!(seq(auto.as_str(), "STARTED") < seq(auto.as_str(), "CANCELLED"));
    assert!(seq(auto.as_str(), "CANCELLED") < seq("queued-after-job", "STARTED"));
    assert!(seq("queued-after-job", "STARTED") < seq("queued-after-job", "COMPLETED"));
    host.shutdown_turn_streams().await;
    drain.abort();
}

fn host_and_gate() -> (Arc<NorteCodeRaepHost>, Arc<PauseBeforeTestTool>) {
    let reference = norte::ModelRef::new(
        norte::ProviderId::new("test").expect("fixture provider"),
        norte::ModelId::new("scripted").expect("fixture model"),
    );
    let model = Arc::new(
        norte_testing::ScriptedModel::new(reference)
            .turn_tool_call(
                norte::CallId::new(),
                "shell",
                &json!({"script":"sleep 15","timeout_ms":0,"detach":true}),
            )
            .turn_text("first finished")
            .turn_tool_call(norte::CallId::new(), "read", &json!({"path":"Cargo.toml"}))
            .turn_text("successor text"),
    );
    let gate = Arc::new(PauseBeforeTestTool::default());
    let host = intercepted_host(model, &gate);
    (host, gate)
}

async fn park_at_autonomous_tool(
    host: &Arc<NorteCodeRaepHost>,
    gate: &PauseBeforeTestTool,
    session: &str,
) -> (u64, TurnId, TurnId) {
    let key = SessionKey::new(session);
    assert!(
        host.service()
            .set_job_turn_policy(&key, norte_code_wire::JobTurnPolicy::Always)
    );
    let first = user_input(session, "turn_2", 2, json!({"prompt":"run a detached job"}));
    let worker = host.clone();
    let task = tokio::spawn(async move { worker.handle(first).await });
    tokio::time::timeout(Duration::from_secs(4), gate.arrived.notified())
        .await
        .expect("first shell entered");
    gate.release.notify_one();
    let frames = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("parent terminates while detached job still runs")
        .expect("worker")
        .expect("turn");
    let terminal = frames
        .iter()
        .find(|f| f.payload["state"] == "COMPLETED")
        .expect("first terminal");
    let after = terminal.seq.expect("sequence");
    assert_eq!(
        terminal.turn_id.as_ref().map(TurnId::as_str),
        Some("turn_2")
    );
    assert!(
        host.service().session_job(&key, "job-1").is_some(),
        "shell started a real job"
    );
    let finish = command(
        session,
        StandardFrameType::CancelJob,
        json!({"job_id":"job-1","grace_ms":0}),
    );
    let finished = tokio::time::timeout(Duration::from_secs(7), host.handle(finish))
        .await
        .expect("job cancellation reported")
        .expect("end actual detached job");
    tokio::time::timeout(Duration::from_secs(4), gate.arrived.notified())
        .await
        .expect("autonomous read entered"); // Its autonomous continuation is now parked before the read call.
    let auto = host
        .service()
        .public_turn_id(&key, 2)
        .expect("actual turn intent");
    assert_ne!(
        auto.as_str(),
        "turn_2",
        "the previous client already owns that public id"
    );
    assert_eq!(finished[0].payload["new_turn_id"], auto.as_str());
    (
        after,
        terminal.turn_id.clone().expect("first public id"),
        auto,
    )
}
