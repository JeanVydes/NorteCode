//! The caller supplies Norte Code's test-only RAEP 2.0 router and the model it installed.
use std::{net::Ipv4Addr, time::Duration};

use crate::{HostConfig, runtime::AgentRuntime};
use norte_code_core::uploads::UploadIndex;
use norte_testing::ScriptedModel;
use raep_types::{MessageId, SessionId, SubjectId};
use raep_types_v2 as raep_types;
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

use super::consumer::{Binding, PROMPT, Result};

use std::sync::Arc;

/// Fixture profile with a chosen stable identity.
pub(super) fn named_profile(id: &str) -> norte_code_config::Agent {
    norte_code_config::Agent {
        id: id.to_owned(),
        ..norte_code_config::Agent::default()
    }
}

/// A model factory that always returns one scripted model.
pub(super) struct SingleModel(pub(super) Arc<dyn norte::Model>);

impl norte_code_agent::ModelFactory for SingleModel {
    fn build(
        &self,
        _spec: &norte_code_agent::ModelSpec,
        _capabilities: &norte::GenerationCapabilities,
    ) -> std::result::Result<Arc<dyn norte::Model>, norte_code_agent::ServiceError> {
        Ok(Arc::clone(&self.0))
    }
}

fn scripted_capabilities() -> norte::GenerationCapabilitiesBuilder {
    norte::GenerationCapabilities::builder()
        .streaming(norte::StreamingGranularity::Delta)
        .input(norte::Modality::Text)
        .output(norte::Modality::Text)
}

/// The spec a scripted host session runs with.
pub(super) fn scripted_spec() -> norte_code_agent::ModelSpec {
    norte_code_agent::ModelSpec {
        quirks: std::collections::BTreeSet::new(),
        provider: "test".to_owned(),
        model: "scripted".to_owned(),
        endpoint: "https://example.invalid/v1".to_owned(),
        api_key: norte_code_config::ApiKey::new("test"),
        schema: norte_code_wire::catalog::WireSchema::OpenAI,
        auth: None,
        capabilities: scripted_capabilities()
            .build()
            .expect("valid scripted capabilities"),
        headers: std::collections::BTreeMap::new(),
        http: norte_code_config::ProviderHttpConfig::default(),
    }
}

// Provision before constructing the router: only a new key returned by the
// real host can acquire its first owner. Never claim a key on remote attach.
pub(super) async fn provision(
    runtime: &AgentRuntime,
    config: &HostConfig,
    uploads: &dyn UploadIndex,
    token: &str,
) -> Result<SessionId> {
    let owner = config
        .auth_principals
        .get(token)
        .ok_or("missing named principal")?;
    let subject = SubjectId::new(owner.as_str())?;
    let profile = runtime.default_agent();
    let key = runtime
        .service
        .start_session_for(profile.to_owned(), Some("Protocol test".into()))
        .await?;
    if runtime
        .service
        .stored_agent_profile(&key)
        .flatten()
        .as_deref()
        != Some(profile)
    {
        return Err("host did not retain the provisioned agent".into());
    }
    let session = SessionId::new(key.as_str())?;
    uploads
        .claim_session(key.as_str(), subject.as_str())
        .await?;
    if uploads.session_owner(key.as_str()).await?.as_deref() != Some(owner.as_str()) {
        return Err("the owner claim was not retained".into());
    }
    Ok(session)
}

pub(super) async fn exercise(
    app: axum::Router,
    model: &ScriptedModel,
    binding: Binding,
    session: &SessionId,
    round_trip: impl AsyncFnOnce(&str, &SessionId) -> Result<MessageId>,
) -> Result<MessageId> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let (stop, shutdown) = oneshot::channel();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = shutdown.await;
    });
    let consumer = async {
        let result = round_trip(&origin, session).await;
        let _ = stop.send(());
        result
    };
    let (network, result) = timeout(Duration::from_secs(30), async {
        tokio::join!(server.into_future(), Box::pin(consumer))
    })
    .await
    .map_err(|_| format!("{binding:?}: timed out during client exchange or shutdown"))?;
    network?;
    let reply = result?;

    let requests = model.requests();
    let [request] = requests.as_slice() else {
        return Err(format!(
            "{binding:?}: expected one inference, got {}",
            requests.len()
        )
        .into());
    };
    let mut inputs = request
        .messages
        .iter()
        .filter(|message| message.role == norte::Role::User);
    assert_eq!(inputs.next().ok_or("missing input")?.text(), PROMPT);
    assert!(inputs.next().is_none());
    assert_eq!(request.tools, [] as [norte::ToolSpec; 0]);
    Ok(reply)
}
