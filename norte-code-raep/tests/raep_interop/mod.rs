//! A pure RAEP client against the real configured Norte Code runtime on loopback.
mod adapter;
mod admission;
#[cfg(unix)]
mod cli;
mod consumer;
mod fixture;
mod local;
mod managed;
mod reconnect;
mod restart;

use crate::{HostConfig, runtime::AgentRuntime, storage};
use fixture::{SingleModel, named_profile, scripted_spec};
use norte_code_agent::Service;
use norte_code_core::{Store, catalog::Catalog, directory::DirectoryBackend};
use norte_testing::ScriptedModel;
use std::{collections::HashMap, sync::Arc};

#[tokio::test]
async fn existing_text_session_over_both_raep_bindings() -> consumer::Result<()> {
    for binding in [consumer::Binding::WebSocket, consumer::Binding::HttpSse] {
        Box::pin(run(binding, consumer::round_trip, std::convert::identity)).await?;
    }
    Ok(())
}

#[tokio::test]
async fn shared_prompt_over_both_raep_bindings() -> consumer::Result<()> {
    for binding in [consumer::Binding::WebSocket, consumer::Binding::HttpSse] {
        Box::pin(run(binding, shared_prompt, std::convert::identity)).await?;
    }
    Ok(())
}

async fn shared_prompt(
    endpoint: &raep_net::Endpoint,
    binding: consumer::Binding,
    session: &raep_types_v2::SessionId,
) -> consumer::Result<raep_types_v2::MessageId> {
    let carrier = binding.open(endpoint).await?;
    let reply =
        norte_code_client::prompt::existing_text(carrier, session, consumer::PROMPT).await?;
    assert_eq!(
        reply.value.content.as_slice(),
        &[raep_types_v2::ContentPart::Text(consumer::REPLY.into())]
    );
    Ok(reply.value.id)
}

async fn run(
    binding: consumer::Binding,
    round_trip: impl AsyncFnOnce(
        &raep_net::Endpoint,
        consumer::Binding,
        &raep_types_v2::SessionId,
    ) -> consumer::Result<raep_types_v2::MessageId>,
    decorate: impl FnOnce(axum::Router) -> axum::Router,
) -> consumer::Result<()> {
    run_at(
        binding,
        async |origin, session| {
            let endpoint = raep_net::Endpoint::new(origin, TOKEN)?;
            round_trip(&endpoint, binding, session).await
        },
        decorate,
    )
    .await
}

// The binary receives only the bound loopback origin, not an in-process carrier.
async fn run_at(
    binding: consumer::Binding,
    round_trip: impl AsyncFnOnce(
        &str,
        &raep_types_v2::SessionId,
    ) -> consumer::Result<raep_types_v2::MessageId>,
    decorate: impl FnOnce(axum::Router) -> axum::Router,
) -> consumer::Result<()> {
    // A fresh one-owner directory for each carrier, with no runtime tools,
    // title generation, compaction, plugins, retries or provider network.
    let storage = storage::open(storage::Backend::Memory, None).await?;
    let model = Arc::new(
        ScriptedModel::new(norte_testing::model("test/scripted")).turn_text(consumer::REPLY),
    );
    let (runtime, config) = host(
        storage.store,
        storage.blobs,
        storage.directory.clone(),
        model.clone(),
    )
    .await?;
    let session = fixture::provision(&runtime, &config, storage.uploads.as_ref(), TOKEN).await?;
    let app = adapter::loopback_router(&runtime, config, storage.uploads)?;
    let reply = fixture::exercise(decorate(app), &model, binding, &session, round_trip).await?;
    runtime.service.shutdown().await?;
    check_directory(storage.directory.as_ref(), &session, &reply).await
}

const TOKEN: &str = "local-protocol-test-token";

fn closed_profile() -> norte_code_config::Agent {
    let mut profile = named_profile("norte-code");
    profile.compaction.enabled = false;
    profile.retry.max_attempts = 0;
    profile.skills.enabled = false;
    profile.tools.enabled = vec!["read".to_owned()];
    profile.tools.disabled = vec!["read".to_owned()];
    profile
}

async fn host(
    graph: Arc<dyn Store>,
    blobs: Arc<dyn norte::BlobStore>,
    directory: Arc<dyn DirectoryBackend>,
    model: Arc<ScriptedModel>,
) -> consumer::Result<(AgentRuntime, Arc<HostConfig>)> {
    let profile = closed_profile();
    let service = Service::with_directory(
        profile,
        Arc::new(Catalog::default()),
        Some(scripted_spec()),
        Arc::new(SingleModel(model)),
        graph,
        blobs,
        directory,
        "Protocol test",
    )
    .await?;
    let runtime = AgentRuntime::from_service(Arc::new(service), "norte-code".into())?;
    let config = Arc::new(HostConfig {
        auth_principals: HashMap::from([(TOKEN.to_owned(), "test-owner".into())]),
        ..HostConfig::default()
    });
    Ok((runtime, config))
}

async fn check_directory(
    directory: &dyn DirectoryBackend,
    session: &raep_types_v2::SessionId,
    reply: &raep_types_v2::MessageId,
) -> consumer::Result<()> {
    let sessions = directory.sessions().await?;
    let [row] = sessions.as_slice() else {
        return Err("expected exactly one stored session".into());
    };
    assert_eq!(row.key, session.as_str());
    let stats = row.stats.as_ref().ok_or("missing stored session stats")?;
    let [boundary] = stats.turn_boundaries.as_slice() else {
        return Err("expected exactly one terminal turn boundary".into());
    };
    let head = boundary.head.ok_or("missing committed assistant node")?;
    assert_eq!(head.to_string(), reply.as_str());
    assert_eq!(stats.pending_terminal_turn, None);
    assert_eq!(directory.requests(None).await?.len(), 1);
    Ok(())
}
