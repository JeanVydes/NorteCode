//! Child turns have their own transcript and replay independent of the parent rail.
use super::*;

fn delegation_host(
    model: Arc<dyn norte::Model>,
    automatic: bool,
) -> (Arc<Service>, Arc<NorteCodeRaepHost>) {
    let service = test_service(Some(scripted_spec()), SingleModel(model));
    let mut profile = named_profile("norte-code");
    profile.delegates = vec![profile.id.clone()];
    profile.tools.auto_turn_on_job_end = automatic;
    let host = Arc::new(
        NorteCodeRaepHost::new(
            AgentRuntime::new(
                service.clone(),
                std::collections::BTreeMap::from([(profile.id.clone(), profile)]),
                "norte-code",
            )
            .expect("runtime"),
            HostConfig::default(),
            Arc::new(MemoryReplayJournal::new(1024 * 1024)),
        )
        .expect("host"),
    );
    service.install_subagent_runner();
    (service, host)
}

#[tokio::test]
async fn subagent_children_publish_ordered_turns_to_their_own_replay_and_live_stream() {
    let reference = norte::ModelRef::new(
        norte::ProviderId::new("test").expect("provider"),
        norte::ModelId::new("scripted").expect("model"),
    );
    let markers = ["amber-moon", "violet-river"];
    let mut model = norte_testing::ScriptedModel::new(reference);
    for marker in markers {
        // Either the child or the parent's post-tool inference may poll first.
        model = model
            .turn_tool_call(
                norte::CallId::new(),
                "spawn_agent",
                &json!({"task": "state marker", "title": marker, "lifetime": "session"}),
            )
            .turn_text(marker)
            .turn_text(marker);
    }
    let (service, host) = delegation_host(Arc::new(model), false);
    let drain = host.spawn_delegation_drain().expect("detached drain");
    let parent = attach_session(&host).await;
    let mut keys = Vec::new();

    for marker in markers {
        let mut live = host.subscribe();
        host.handle(user_input(
            &parent,
            marker,
            3,
            json!({"prompt":"delegate one task"}),
        ))
        .await
        .expect("real parent turn");
        let child = service
            .children_of(&SessionKey::new(&parent))
            .into_iter()
            .find(|c| c.title.as_deref() == Some(marker))
            .expect("real child")
            .session_id;
        let frames = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut own = Vec::new();
            loop {
                let f = live.recv().await.expect("frame");
                if f.session_id != child {
                    continue;
                }
                let done = f.kind == standard(StandardFrameType::TurnStateChanged)
                    && f.payload["state"] == "COMPLETED";
                own.push(f);
                if done {
                    return own;
                }
            }
        })
        .await
        .expect("child publishes a terminal without any direct client request");
        let start = frames
            .iter()
            .position(|f| {
                f.kind == standard(StandardFrameType::TurnStateChanged)
                    && f.payload["state"] == "STARTED"
            })
            .expect("child start");
        let delta = frames
            .iter()
            .position(|f| {
                f.kind == standard(StandardFrameType::TokenDelta) && f.payload["delta"] == marker
            })
            .expect("child text");
        let finish = frames.last().expect("terminal");
        assert!(start < delta && frames[delta].seq < finish.seq);
        assert!(finish.turn_id.is_some());
        assert_eq!(frames[start].turn_id, finish.turn_id);
        assert_eq!(frames[delta].turn_id, finish.turn_id);
        keys.push(child);
    }
    for (key, marker) in keys.iter().zip(markers) {
        let replay = host
            .replay_after(key, 0)
            .await
            .expect("observer replay")
            .frames;
        assert!(replay.iter().all(|f| &f.envelope.session_id == key));
        let deltas: Vec<_> = replay
            .iter()
            .filter(|f| f.envelope.kind == standard(StandardFrameType::TokenDelta))
            .filter_map(|f| f.envelope.payload["delta"].as_str())
            .collect();
        assert_eq!(
            deltas,
            [marker],
            "sibling content must not enter this session"
        );
    }
    drain.abort();
}

const GATED_TASK: &str = "pause until the parent's first terminal receipt";

struct GatedChildModel {
    parent: norte_testing::ScriptedModel,
    child: norte_testing::ScriptedModel,
    release: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl norte::Model for GatedChildModel {
    fn reference(&self) -> &norte::ModelRef {
        self.parent.reference()
    }
    fn capabilities(&self) -> &norte::GenerationCapabilities {
        self.parent.capabilities()
    }
    fn continuity(&self) -> &dyn norte::ContinuityAdapter {
        self.parent.continuity()
    }
    async fn stream(&self, request: norte::ModelRequest) -> norte::Result<norte::ModelStream> {
        if request.messages.iter().any(|m| {
            m.role == norte::Role::User && m.parts.iter().any(|p| p.as_text() == Some(GATED_TASK))
        }) {
            self.release.notified().await;
            self.child.stream(request).await
        } else {
            self.parent.stream(request).await
        }
    }
}

#[tokio::test]
async fn subagent_child_completion_starts_a_distinct_parent_turn_live_and_on_replay() {
    let reference = norte::ModelRef::new(
        norte::ProviderId::new("test").expect("provider"),
        norte::ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(GatedChildModel {
        parent: norte_testing::ScriptedModel::new(reference.clone())
            .turn_tool_call(
                norte::CallId::new(),
                "spawn_agent",
                &json!({"task":GATED_TASK,"lifetime":"session"}),
            )
            .turn_text("parent settled")
            .turn_text("continued after child"),
        child: norte_testing::ScriptedModel::new(reference).turn_text("child settled"),
        release: tokio::sync::Notify::new(),
    });
    let (_, host) = delegation_host(model.clone(), true);
    let drain = host.spawn_delegation_drain().expect("delegation drain");
    let parent = attach_session(&host).await;
    let mut live = host.subscribe();
    let submitted = Box::pin(host.handle(user_input(
        &parent,
        "original-parent",
        3,
        json!({"prompt":"delegate then finish"}),
    )));
    let observe = async {
        let mut witness = Vec::new();
        let mut terminals = 0;
        loop {
            let f = live.recv().await.expect("live frame");
            if f.session_id != parent {
                continue;
            }
            let is_terminal = f.kind == standard(StandardFrameType::TurnStateChanged)
                && f.payload["state"] == "COMPLETED";
            witness.push(f);
            if is_terminal {
                terminals += 1;
                if terminals == 2 {
                    break;
                }
                // No sleeps: the child cannot finish before this observed parent boundary.
                model.release.notify_one();
            }
        }
        witness
    };
    let (response, live) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(submitted, observe)
    })
    .await
    .expect("both parent turns complete");
    response.expect("single client request");
    let observed: Vec<_> = live.iter().filter_map(parent_observation).collect();
    let replay = host.replay_after(&parent, 0).await.expect("replay");
    let replayed: Vec<_> = replay
        .frames
        .iter()
        .filter_map(|f| parent_observation(&f.envelope))
        .collect();
    assert_eq!(
        observed, replayed,
        "parent replay is identical to the live receipt"
    );
    assert_eq!(
        observed
            .iter()
            .map(|(_, _, value)| value.as_str())
            .collect::<Vec<_>>(),
        [
            "STARTED",
            "redacted tool arguments",
            "parent settled",
            "COMPLETED",
            "STARTED",
            "continued after child",
            "COMPLETED"
        ]
    );
    assert!(observed.windows(2).all(|w| w[0].0 < w[1].0));
    let first = TurnId::new("original-parent").expect("client turn");
    let automatic = observed[4].1.as_ref().expect("autonomous identity");
    assert_ne!(automatic, &first);
    assert!(
        observed[..4]
            .iter()
            .all(|(_, id, _)| id.as_ref() == Some(&first))
    );
    assert!(
        observed[4..]
            .iter()
            .all(|(_, id, _)| id.as_ref() == Some(automatic))
    );
    drain.abort();
}

fn parent_observation(f: &Envelope<Value>) -> Option<(Option<u64>, Option<TurnId>, String)> {
    if f.kind == standard(StandardFrameType::TurnStateChanged)
        && matches!(f.payload["state"].as_str(), Some("COMPLETED" | "STARTED"))
    {
        Some((
            f.seq,
            f.turn_id.clone(),
            f.payload["state"].as_str()?.to_owned(),
        ))
    } else if f.kind == standard(StandardFrameType::TokenDelta) {
        use norte_code_wire::payload::{TokenChannel, TokenDelta};
        let d: TokenDelta = serde_json::from_value(f.payload.clone()).expect("typed delta");
        let value = match d.channel {
            TokenChannel::Text => d.delta,
            TokenChannel::ToolArguments => {
                assert!(d.delta.is_empty(), "public tool arguments must be redacted");
                "redacted tool arguments".to_owned()
            }
            TokenChannel::Reasoning => panic!("unexpected reasoning on this scripted parent"),
        };
        Some((f.seq, f.turn_id.clone(), value))
    } else {
        None
    }
}
