//! Even an empty publisher rules out the stationary text fixture. A trusted
//! embedded observation still runs but does not issue an input receipt.
use super::{TOKEN, check_directory, consumer, fixture, host, storage};
use crate::NorteCodeRaepHost;
use norte_code_agent::service::{InputIdentity, ObservedTurn, SubmitError, TurnFact};
use norte_code_core::session_stats::input_receipts::InputAdmission;
use norte_code_plugin_host::{PluginHostAdapter, Plugins};
use norte_code_wire::{SessionKey, plugin_manifest::CompositionPolicy};
use norte_testing::ScriptedModel;
use raep_types_v2::MessageId;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::{sync::oneshot, time::timeout};

#[tokio::test]
async fn empty_registry_denies_receipted_input_but_allows_local_observation() -> consumer::Result<()>
{
    let registry = PluginHostAdapter::new();
    registry.try_install_plugins(Arc::new(Plugins::new()), &[], &CompositionPolicy::default())?;
    assert!(registry.composition().is_some_and(|c| c.order.is_empty()));
    for publisher in [None, Some(registry)] {
        timeout(Duration::from_secs(10), Box::pin(exercise(publisher))).await??;
    }
    Ok(())
}

async fn exercise(publisher: Option<Arc<PluginHostAdapter>>) -> consumer::Result<()> {
    let storage = storage::open(storage::Backend::Memory, None).await?;
    let directory = storage.directory;
    let model = Arc::new(
        ScriptedModel::new(norte_testing::model("test/scripted")).turn_text(consumer::REPLY),
    );
    let (runtime, config) = host(
        storage.store,
        storage.blobs,
        directory.clone(),
        model.clone(),
    )
    .await?;
    let session = fixture::provision(&runtime, &config, storage.uploads.as_ref(), TOKEN).await?;
    let key = SessionKey::new(session.as_str());
    let config = Arc::into_inner(config).ok_or("shared host configuration")?;
    let host = NorteCodeRaepHost::new(runtime, config, storage.replay)?;
    let configured = publisher.is_some();
    let host = match publisher {
        Some(adapter) => host.with_plugin_host(adapter)?,
        None => host,
    };
    let service = &host.runtime.service;
    let issuer = host
        .config
        .auth_principals
        .get(TOKEN)
        .ok_or("missing principal")?;
    assert!(service.tools(Some(&key))?.is_empty());
    let before = directory.sessions().await?;
    let identity = || InputIdentity {
        issuer: issuer.clone(),
        invocation: "one-input".into(),
        fingerprint: Sha256::digest(consumer::PROMPT.as_bytes()).into(),
    };
    let (sender, mut receiver) = oneshot::channel();
    let submitted = service
        .submit_text_input(
            key.clone(),
            consumer::PROMPT.into(),
            identity(),
            move |id, reader| {
                let _ = sender.send((id, reader));
            },
        )
        .await;
    let (reader, execution) = if configured {
        assert!(matches!(submitted, Err(SubmitError::Denied)));
        assert!(matches!(
            receiver.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert_eq!(directory.sessions().await?, before);
        assert_eq!(
            directory.requests(None).await?,
            [] as [norte_code_wire::TelemetryRecord; 0]
        );
        assert!(model.requests().is_empty());
        (
            service
                .observe_text_turn(key, consumer::PROMPT.into())
                .await?,
            None,
        )
    } else {
        let execution = submitted?;
        let (retained, reader) = receiver.try_recv()?;
        assert_eq!(retained, execution);
        (reader, Some(execution))
    };
    let reply = committed_reply(&reader).await?;
    service.shutdown().await?;
    check_request(&model)?;
    check_directory(directory.as_ref(), &session, &reply).await?;
    let mut rows = directory.sessions().await?;
    let [row] = rows.as_mut_slice() else {
        return Err("expected a single session".into());
    };
    let stats = row.stats.as_mut().ok_or("missing stored stats")?;
    if let Some(execution) = execution {
        let id = identity();
        assert!(matches!(
            stats.input_receipts.reserve(&id.issuer, &id.invocation, id.fingerprint)?,
            InputAdmission::Accepted { execution: saved, turn } if saved == execution && turn.get() == 1
        ));
    } else {
        assert!(stats.input_receipts.is_empty());
    }
    Ok(())
}

fn check_request(model: &ScriptedModel) -> consumer::Result<()> {
    let requests = model.requests();
    let [request] = requests.as_slice() else {
        return Err("expected one inference".into());
    };
    assert_eq!(request.tools, [] as [norte::ToolSpec; 0]);
    let mut inputs = request
        .messages
        .iter()
        .filter(|m| m.role == norte::Role::User);
    assert_eq!(
        inputs.next().ok_or("missing input")?.text(),
        consumer::PROMPT
    );
    assert!(inputs.next().is_none());
    Ok(())
}

async fn committed_reply(reader: &ObservedTurn) -> consumer::Result<MessageId> {
    let mut cursor = None;
    let mut facts = Vec::new();
    while let Some((next, fact)) = reader.next(cursor).await? {
        cursor = Some(next);
        if !matches!(fact, TurnFact::Phase(_)) {
            facts.push(fact);
        }
    }
    let [
        TurnFact::Started(1),
        TurnFact::Opened(open),
        TurnFact::Text {
            message,
            index: 0,
            text,
        },
        TurnFact::Closed(close),
        TurnFact::Finished {
            committed: true,
            cancelled: false,
            error: None,
            policy_stopped: false,
            ..
        },
    ] = facts.as_slice()
    else {
        return Err("expected one committed text turn".into());
    };
    assert_eq!(open, message);
    assert_eq!(close, message);
    assert_eq!(text.as_ref(), consumer::REPLY);
    Ok(MessageId::new(message.to_string())?)
}
