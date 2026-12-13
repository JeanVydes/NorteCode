//! A pure RAEP client against the real configured Norte Code runtime on loopback.
mod adapter;
mod consumer;
mod fixture;

use super::{SingleModel, named_profile, scripted_spec};
use crate::{HostConfig, runtime::AgentRuntime, storage};
use norte_code_agent::Service;
use norte_code_core::catalog::Catalog;
use norte_testing::ScriptedModel;
use std::{collections::HashMap, sync::Arc};

#[tokio::test]
async fn existing_text_session_over_both_raep_bindings() -> consumer::Result<()> {
    for binding in [consumer::Binding::WebSocket, consumer::Binding::HttpSse] {
        Box::pin(run(binding)).await?;
    }
    Ok(())
}

async fn run(binding: consumer::Binding) -> consumer::Result<()> {
    // A fresh one-owner directory for each carrier, with no runtime tools,
    // title generation, compaction, plugins, retries or provider network.
    let storage = storage::open(storage::Backend::Memory, None).await?;
    let mut profile = named_profile("norte-code");
    profile.compaction.enabled = false;
    profile.retry.max_attempts = 0;
    profile.skills.enabled = false;
    profile.tools.enabled = vec!["read".to_owned()];
    profile.tools.disabled = vec!["read".to_owned()];
    let reference = norte_testing::model("test/scripted");
    let model = Arc::new(ScriptedModel::new(reference).turn_text(consumer::REPLY));
    let service = Service::with_directory(
        profile,
        Arc::new(Catalog::default()),
        Some(scripted_spec()),
        Arc::new(SingleModel(model.clone())),
        storage.store,
        storage.blobs,
        storage.directory.clone(),
        "Protocol test",
    )
    .await?;
    let runtime = AgentRuntime::from_service(Arc::new(service), "norte-code".into())?;
    let token = "local-protocol-test-token";
    let config = Arc::new(HostConfig {
        auth_principals: HashMap::from([(token.to_owned(), "test-owner".into())]),
        ..HostConfig::default()
    });
    let session = fixture::provision(&runtime, &config, storage.uploads.as_ref(), token).await?;
    let app = adapter::loopback_router(&runtime, config, storage.uploads)?;
    let reply = fixture::exercise(app, token, &model, binding, &session).await?;
    runtime.service.shutdown().await?;
    let sessions = storage.directory.sessions().await?;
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
    assert_eq!(storage.directory.requests(None).await?.len(), 1);
    Ok(())
}
