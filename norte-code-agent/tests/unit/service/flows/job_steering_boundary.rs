//! A report which arrives around the final steering point is consumed exactly once.
use super::super::*;
use crate::runtime::ConsultationPoint;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Notify;

struct LastChance {
    point: ConsultationPoint,
    paused: AtomicBool,
    arrived: Notify,
    go: Notify,
}
#[async_trait]
impl TurnInterceptor for LastChance {
    fn name(&self) -> &'static str {
        "job-report-boundary"
    }
    async fn intercept(&self, ctx: &InterceptionContext<'_>) -> norte::Result<Interception> {
        if ctx.point == self.point && !self.paused.swap(true, Ordering::SeqCst) {
            self.arrived.notify_one();
            self.go.notified().await;
        }
        Ok(Interception::Continue)
    }
}

#[tokio::test]
async fn a_real_job_result_before_or_after_final_steering_is_consumed_once() {
    for late in [false, true] {
        tokio::time::timeout(Duration::from_secs(8), exercise(late))
            .await
            .expect(if late {
                "late report needs its own turn"
            } else {
                "active turn consumes report"
            });
    }
}

async fn exercise(late: bool) {
    let (svc, model, gate) = setup(late);
    svc.install_subagent_runner();
    let key = svc
        .start_session(Some("Ordered job".to_owned()))
        .await
        .expect("session");
    assert!(svc.set_job_turn_policy(&key, norte_code_wire::JobTurnPolicy::Always));
    let engine = svc.require_record(&key).expect("record").0;
    let mut auto = svc.delegation_rx_take().expect("publication");
    let shell = svc
        .tools(Some(&key))
        .expect("registry")
        .execute(
            &ToolContext::new()
                .with_session(engine)
                .with_call(CallId::new()),
            &ToolName::new("shell").expect("shell"),
            serde_json::json!({"script":"sleep 30","detach":true,"timeout_ms":0}),
        )
        .await
        .expect("process");
    assert!(!shell.is_error, "{shell:?}");
    let id = svc.jobs.list(Some(engine))[0].id.clone();
    let stream = svc
        .start_turn(
            1,
            Some(key.clone()),
            Some("primary input".into()),
            vec![],
            None,
            false,
        )
        .await
        .expect("primary");
    let primary = tokio::spawn(async move { stream.collect::<Vec<_>>().await });
    gate.arrived.notified().await;
    let job = svc
        .stop_session_job_with_grace(&key, &id, Some(Duration::ZERO))
        .await
        .expect("real job exits");
    assert_eq!(job.state, norte_code_wire::JobState::Killed);
    let report = format!("job:{id}");
    while !svc.steering.is_pending(engine, &report) {
        tokio::task::yield_now().await;
    }
    assert!(
        svc.active_turn(&key).is_some(),
        "parent has not finished yet"
    );
    gate.go.notify_one();
    let direct = primary.await.expect("primary completed");
    let applied = |event: &ServerEvent| matches!(&event.kind, ServerEventKind::SteerApplied(notice) if notice.ids.contains(&report));
    let count = direct.iter().filter(|event| applied(event)).count();
    assert_eq!(count, usize::from(!late));
    if late {
        let mut seen = vec![];
        loop {
            let event = auto.recv().await.expect("autonomous continuation");
            let done = matches!(event.kind, ServerEventKind::TurnFinished(_));
            seen.push(event);
            if done {
                break;
            }
        }
        assert_eq!(seen.iter().filter(|e| applied(e)).count(), 1);
        assert!(
            seen.iter()
                .any(|e| matches!(&e.kind, ServerEventKind::TurnStarted(s) if s.turn == 2))
        );
    }
    assert_eq!(
        svc.session_job_receiving_turn(&key, &id),
        Some(if late { 2 } else { 1 })
    );
    assert_eq!(model.request_count(), 2);
    let history = svc.session_history_with_turns(&key).await.expect("history");
    let deliveries: Vec<_> = history
        .iter()
        .filter(|(_, role, _, text, _, _)| {
            *role == norte_code_wire::MessageRole::User && text.contains(&id)
        })
        .map(|row| row.0)
        .collect();
    assert_eq!(deliveries, [Some(if late { 2 } else { 1 })]);
    assert!(!svc.steering.is_pending(engine, &report));
    svc.shutdown().await.expect("shutdown");
}

fn setup(late: bool) -> (Arc<Service>, Arc<ScriptedModel>, Arc<LastChance>) {
    let gate = Arc::new(LastChance {
        point: if late {
            ConsultationPoint::EndOfTurn
        } else {
            ConsultationPoint::PreflightRequest
        },
        paused: AtomicBool::new(false),
        arrived: Notify::new(),
        go: Notify::new(),
    });
    let model = Arc::new(
        ScriptedModel::new(ModelRef::new(
            ProviderId::new("test").expect("provider"),
            ModelId::new("scripted").expect("model"),
        ))
        .turn_text("primary")
        .turn_text("job report acknowledged"),
    );
    let svc = Arc::new(
        Service::new(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: model.clone(),
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service")
        .with_interceptor(gate.clone()),
    );
    (svc, model, gate)
}
