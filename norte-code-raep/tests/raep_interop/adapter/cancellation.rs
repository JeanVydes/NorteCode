//! Only the installed model is gated. All requests, including denials, go
//! through real RAEP authentication, attachment admission and dispatch.
mod peer;
use super::super::{
    SingleModel,
    consumer::{Binding, Result},
    fixture, named_profile, scripted_spec,
};
use crate::{HostConfig, runtime::AgentRuntime, storage};
use norte_code_agent::Service;
use norte_code_core::catalog::Catalog;
use norte_testing::ScriptedModel;
use peer::Peer;
use raep_net::Endpoint;
use raep_types_v2::{
    AttachAccess, ExecutionId, ExecutionOutcome, InvocationId, SessionId, StandardErrorCode as Code,
};
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Notify, oneshot},
    time::timeout,
};

const OWNER: &str = "local-controller";
const OTHER: &str = "local-other";

struct GatedModel {
    script: ScriptedModel,
    calls: AtomicUsize,
    arrived: Notify,
    release: Notify,
}

#[async_trait::async_trait]
impl norte::Model for GatedModel {
    fn reference(&self) -> &norte::ModelRef {
        self.script.reference()
    }
    fn capabilities(&self) -> &norte::GenerationCapabilities {
        self.script.capabilities()
    }
    fn continuity(&self) -> &dyn norte::ContinuityAdapter {
        self.script.continuity()
    }
    async fn stream(&self, request: norte::ModelRequest) -> norte::Result<norte::ModelStream> {
        assert_eq!(request.tools, [] as [norte::ToolSpec; 0]);
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.arrived.notify_one();
        self.release.notified().await;
        self.script.stream(request).await
    }
}

#[tokio::test]
async fn only_the_controller_can_signal_the_exact_running_execution() -> Result<()> {
    for binding in [Binding::WebSocket, Binding::HttpSse] {
        timeout(Duration::from_secs(30), Box::pin(run(binding)))
            .await
            .map_err(|_| format!("{binding:?}: cancellation witness timed out"))??;
    }
    Ok(())
}

async fn run(binding: Binding) -> Result<()> {
    let storage = storage::open(storage::Backend::Memory, None).await?;
    let mut profile = named_profile("norte-code");
    profile.compaction.enabled = false;
    profile.retry.max_attempts = 0;
    profile.skills.enabled = false;
    profile.tools.enabled = vec!["read".to_owned()];
    profile.tools.disabled = profile.tools.enabled.clone();
    let model = Arc::new(GatedModel {
        script: ScriptedModel::new(norte_testing::model("test/scripted")).turn_text("hello"),
        calls: AtomicUsize::new(0),
        arrived: Notify::new(),
        release: Notify::new(),
    });
    let service = Service::with_directory(
        profile,
        Arc::new(Catalog::default()),
        Some(scripted_spec()),
        Arc::new(SingleModel(model.clone())),
        storage.store,
        storage.blobs,
        storage.directory.clone(),
        "Cancellation test",
    )
    .await?;
    let runtime = AgentRuntime::from_service(Arc::new(service), "norte-code".into())?;
    let config = Arc::new(HostConfig {
        auth_principals: HashMap::from([
            (OWNER.to_owned(), "owner".into()),
            (OTHER.to_owned(), "other".into()),
        ]),
        ..HostConfig::default()
    });
    let uploads = storage.uploads.as_ref();
    let session = fixture::provision(&runtime, &config, uploads, OWNER).await?;
    let sessions = Sessions {
        same_owner: fixture::provision(&runtime, &config, uploads, OWNER).await?,
        foreign: fixture::provision(&runtime, &config, uploads, OTHER).await?,
        target: session,
    };
    let app = super::loopback_router(&runtime, config, storage.uploads)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let (stop, shutdown) = oneshot::channel();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = shutdown.await;
    });
    let client = async {
        let result = exercise(&origin, binding, &sessions, &model).await;
        let _ = stop.send(());
        result
    };
    let (network, result) = tokio::join!(server.into_future(), Box::pin(client));
    network?;
    result?;
    runtime.service.shutdown().await?;
    assert_eq!(model.calls.load(Ordering::SeqCst), 2);
    assert_eq!(model.script.requests().len(), 1);
    for row in storage.directory.sessions().await? {
        let stats = row.stats.ok_or("missing stats")?;
        let turns = if row.key == sessions.target.as_str() {
            2
        } else {
            0
        };
        assert_eq!(stats.turn_boundaries.len(), turns);
        assert_eq!(stats.pending_terminal_turn, None);
    }
    Ok(())
}

struct Sessions {
    target: SessionId,
    same_owner: SessionId,
    foreign: SessionId,
}

async fn exercise(
    origin: &str,
    binding: Binding,
    sessions: &Sessions,
    model: &GatedModel,
) -> Result<()> {
    let owner = Endpoint::new(origin, OWNER)?;
    let other = Endpoint::new(origin, OTHER)?;
    let control = AttachAccess::AcquireController;
    let mut first = Peer::open(&owner, binding, &sessions.target, control.clone(), None).await?;
    let mut observer = Peer::open(
        &owner,
        binding,
        &sessions.target,
        AttachAccess::Observe,
        None,
    )
    .await?;
    let execution = first.submit().await?;
    model.arrived.notified().await;
    let invocation = InvocationId::generate();
    observer
        .refused(&execution, &invocation, Code::Forbidden)
        .await?;
    observer.shutdown().await?;

    let mut wrong =
        Peer::open(&owner, binding, &sessions.same_owner, control.clone(), None).await?;
    wrong
        .refused(&execution, &invocation, Code::NotFound)
        .await?;
    wrong.shutdown().await?;
    let mut foreign = Peer::open(&other, binding, &sessions.foreign, control, None).await?;
    foreign
        .refused(&execution, &invocation, Code::Forbidden)
        .await?;
    foreign.shutdown().await?;
    let alias = ExecutionId::new(execution.as_str().replace('-', ""))?;
    first.refused(&alias, &invocation, Code::Forbidden).await?;

    // The new grant wins *before* the old controller attempts admission.
    let mut current = first.replace(&owner, binding).await?;
    first
        .refused(&execution, &invocation, Code::Forbidden)
        .await?;
    first.shutdown().await?;
    current.cancel(&execution, &invocation).await?;
    current
        .settled(&execution, ExecutionOutcome::Cancelled)
        .await?;

    // Even a replay needs a current controller. The accepted receipt survives
    // replacement, but neither it nor a fresh late request may stop the next turn.
    let mut resumed = current.replace(&owner, binding).await?;
    current
        .refused(&execution, &invocation, Code::Forbidden)
        .await?;
    current.shutdown().await?;
    let successor = resumed.submit().await?;
    assert_ne!(successor, execution);
    model.arrived.notified().await;
    resumed.cancel(&execution, &invocation).await?;
    resumed
        .refused(&execution, &InvocationId::generate(), Code::Conflict)
        .await?;
    model.release.notify_one();
    resumed
        .settled(
            &successor,
            ExecutionOutcome::Completed { stop_reason: None },
        )
        .await?;
    resumed.shutdown().await
}
