//! Authenticated and idempotent registered or session-bound agent creation.
#[allow(clippy::wildcard_imports)]
use super::*;
use crate::host::session_keys::CreateAdmission;

pub(in crate::http) async fn create_session(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let body = body.map_or(Value::Null, |Json(value)| value);
    let agent_id = body
        .get("agent_id")
        .and_then(Value::as_str)
        .filter(|agent| !agent.is_empty())
        .unwrap_or_else(|| host.agent_id());
    if host.agent(agent_id, &principal).is_none() {
        return invalid(&format!("unknown agent `{agent_id}`"));
    }
    if body.get("labels").is_some_and(|value| !value.is_null()) {
        return invalid("labels are not supported by this host");
    }
    let idempotency = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    // One admission per principal and key, decided under the lock of the map
    // that holds them: a repeated key gets the session it made, a concurrent
    // one waits for it, and unrelated creations do not wait for each other.
    let _claim = if let Some(key) = &idempotency {
        loop {
            match host.admit_create(&principal, key).await {
                CreateAdmission::Known(session) => {
                    return match host.session_summary(&session, &principal).await {
                        Some(summary) => (StatusCode::OK, Json(summary)).into_response(),
                        None => not_found(),
                    };
                }
                // A duplicate of a creation still running: wait for it and read
                // the session it made, or try again if it failed.
                CreateAdmission::InFlight(mut pending) => {
                    let _ = pending.changed().await;
                }
                CreateAdmission::Admitted(claim) => break Some(claim),
            }
        }
    } else {
        None
    };
    let title = body.get("title").and_then(Value::as_str).map(str::to_owned);
    let agent_override = match body.get("agent_override").filter(|value| !value.is_null()) {
        Some(value) => {
            match serde_json::from_value::<norte_code_wire::overrides::AgentOverride>(value.clone())
            {
                Ok(decoded) => Some(decoded),
                Err(error) => return invalid(&format!("agent_override: {error}")),
            }
        }
        None => None,
    };
    let created = if body.get("agent_selection").is_some() {
        let mut unknown = false;
        let request: norte_code_wire::overrides::DefinedSessionRequest<
            norte_code_config::AgentSelection,
        > = match serde_ignored::deserialize(body.clone(), |_| unknown = true) {
            Ok(r) if !unknown => r,
            _ => return invalid("invalid session agent declaration or unknown setting"),
        };
        host.create_defined_session(request, &principal).await
    } else {
        host.create_session(agent_id, title, agent_override.as_ref(), &principal)
            .await
    };
    let session = match created {
        Ok(id) => id,
        Err(error) => return invalid(&error.to_string()),
    };
    if let Some(key) = &idempotency {
        host.remember_create_key(&principal, key, &session).await;
    }
    match host.session_summary(&session, &principal).await {
        Some(summary) => (StatusCode::CREATED, Json(summary)).into_response(),
        None => invalid("created session could not be read back"),
    }
}
