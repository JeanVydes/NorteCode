//! HTTP handlers for the RAEP resources.

#[allow(clippy::wildcard_imports)]
use super::*;
mod create;
pub(super) use create::create_session;

pub(super) async fn list_agents(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    Json(payload(AgentListPayload {
        agents: host.agents(&principal),
        next_cursor: None,
    }))
    .into_response()
}

/// Removes every session and all operational data.
///
/// This is host administration, not a session operation: in a host that names
/// principals it is reserved to the `admin` principal, and a deployment with
/// no authentication has one trust domain and no one to distinguish.
pub(super) async fn clear_data(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    if !host.is_administrator(&principal) {
        return forbidden("this operation needs the admin principal");
    }
    match host.clear_data().await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => invalid(&error.to_string()),
    }
}

pub(super) async fn read_agent(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    match host.agent(&agent_id, &principal) {
        Some(agent) => Json(agent).into_response(),
        None => not_found_message("agent not found"),
    }
}

pub(super) async fn agent_versions(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    match host.agent_versions(&agent_id, &principal) {
        Some(versions) => Json(versions).into_response(),
        None => not_found_message("agent not found"),
    }
}

pub(super) async fn list_sessions(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    Json(payload(SessionListPayload {
        sessions: host.session_summaries(&principal).await,
        next_cursor: None,
    }))
    .into_response()
}

pub(super) async fn list_child_sessions(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    match host.child_sessions(&session_id, &principal).await {
        Some(children) => Json(payload(ChildSessionListPayload {
            children: children
                .into_iter()
                .map(|child| ChildSessionPayload {
                    session_id: child.session_id,
                    title: child.title,
                    state: child.state,
                    agent: child.agent,
                    ..ChildSessionPayload::default()
                })
                .collect(),
        }))
        .into_response(),
        None => not_found(),
    }
}

pub(super) async fn read_session(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    match host.session_summary(&session_id, &principal).await {
        Some(summary) => Json(summary).into_response(),
        None => not_found(),
    }
}

/// The fields a session can be patched with.
///
/// Only the title changes here; the others are accepted as `null` so a client
/// that sends a whole summary back does not fail, and refused when they would
/// change something this host does not store.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SessionPatch {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    labels: Option<Value>,
    #[serde(default)]
    pinned: Option<Value>,
    #[serde(default)]
    archived: Option<Value>,
}

impl SessionPatch {
    /// The title, if the rest of the patch only clears fields.
    ///
    /// # Errors
    ///
    /// Returns what to tell the client when a field it cannot set is not null,
    /// or when no title was sent.
    fn into_title(self) -> Result<String, String> {
        for (name, value) in [
            ("labels", &self.labels),
            ("pinned", &self.pinned),
            ("archived", &self.archived),
        ] {
            if value.as_ref().is_some_and(|value| !value.is_null()) {
                return Err(format!("{name} is not supported by this host"));
            }
        }
        self.title
            .ok_or_else(|| "PATCH must set the title".to_owned())
    }
}

pub(super) async fn patch_session(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    body: Option<Json<Value>>,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let patch: SessionPatch = match body.map_or(Ok(SessionPatch::default()), |Json(value)| {
        serde_json::from_value(value)
    }) {
        Ok(patch) => patch,
        Err(error) => return invalid(&format!("PATCH body: {error}")),
    };
    let title = match patch.into_title() {
        Ok(title) => title,
        Err(message) => return invalid(&message),
    };
    match host.rename_session(&session_id, &title, &principal).await {
        Ok(true) => match host.session_summary(&session_id, &principal).await {
            Some(summary) => Json(summary).into_response(),
            None => not_found(),
        },
        Ok(false) => not_found(),
        Err(error) => invalid(&error.to_string()),
    }
}

pub(super) async fn delete_session(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    match host.delete_session(&session_id, &principal).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found(),
        Err(error) => invalid(&error.to_string()),
    }
}
