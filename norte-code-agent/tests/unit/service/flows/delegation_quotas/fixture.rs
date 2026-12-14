//! Controlled subagent jobs and a reopenable local SQLite service.
use super::*;
use crate::service::subagents::{
    ChildLifetime, SubagentArgs, SubagentOutcome, SubagentRequest, SubagentRunner, SubagentTool,
};
use norte::{Cancellation, SessionId, ToolOutput};

pub(super) struct WaitForStop;
#[async_trait]
impl SubagentRunner for WaitForStop {
    async fn run(
        self: Arc<Self>,
        request: SubagentRequest,
        cancel: Arc<Cancellation>,
    ) -> SubagentOutcome {
        if let Some(started) = request.child_started {
            let _ = started.send(SessionKey::new(request.tool_call_id));
        }
        cancel.cancelled().await;
        SubagentOutcome {
            text: "stopped".to_owned(),
            is_error: true,
            child: None,
            output_schema_valid: None,
        }
    }
}

pub(super) async fn spawn(tool: &SubagentTool, parent: SessionId) -> ToolOutput {
    tool.call_with_context(
        &ToolContext::new()
            .with_session(parent)
            .with_call(CallId::new()),
        SubagentArgs {
            prompt: "wait for stop".into(),
            title: None,
            output_schema: None,
            lifetime: ChildLifetime::Turn,
            agent_id: None,
            context_mode: None,
            delete_after: false,
        },
    )
    .await
    .expect("tool call")
}

pub(super) async fn stop(service: &Service, session: &SessionKey, id: String) -> JobState {
    tokio::time::timeout(
        Duration::from_secs(2),
        service.stop_session_job(session, &id),
    )
    .await
    .expect("worker settled")
    .expect("job")
    .state
}
pub(super) async fn open(path: &std::path::Path) -> Arc<Service> {
    let db = Arc::new(SqliteStore::open(path).await.expect("SQLite"));
    let mut cfg = subagent_config();
    cfg.delegation.max_concurrent = 1;
    cfg.tools.auto_turn_on_job_end = false;
    let service = Arc::new(
        Service::with_directory(
            cfg,
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: Arc::new(AlwaysDone(scripted_model())),
            }),
            db.clone(),
            db.clone(),
            db,
            "system",
        )
        .await
        .expect("service"),
    );
    service.install_subagent_runner();
    service
}

// One successful answer per request, including title and compaction calls.
// A finite sequence sized by deliveries would accidentally test script exhaustion.
struct AlwaysDone(Arc<dyn Model>);
#[async_trait]
impl Model for AlwaysDone {
    fn reference(&self) -> &ModelRef {
        self.0.reference()
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        self.0.capabilities()
    }
    fn continuity(&self) -> &dyn norte::ContinuityAdapter {
        self.0.continuity()
    }
    async fn stream(&self, request: ModelRequest) -> norte::Result<ModelStream> {
        let answer = request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == norte::Role::User)
            .map(norte::Message::text)
            .and_then(|text| {
                text.strip_prefix("Message from delegator:\n")
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "done".to_owned());
        ScriptedModel::new(self.reference().clone())
            .turn_text(&answer)
            .stream(request)
            .await
    }
}
