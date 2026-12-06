use async_trait::async_trait;
use norte_code_wire::ClientRequest;
use norte_code_wire::overrides::{AgentOverride, ModelOverride};
use raep_types::{FrameType, StandardFrameType, TurnId};
use reqwest::header::{AUTHORIZATION, HeaderMap};
use serde_json::Value;
use tokio_stream::iter;

#[async_trait]
impl AgentClient for RemoteClient {
    async fn submit(&self, request: ClientRequest) -> Result<EventStream, ClientError> {
        self.submit_http(request).await
    }

    async fn send_message(
        &self,
        session: &str,
        text: &str,
        attachments: &[norte_code_wire::Attachment],
    ) -> Result<EventStream, ClientError> {
        self.submit_streaming(
            session,
            ClientRequest {
                request_id: 0,
                kind: norte_code_wire::ClientRequestKind::SendMessage {
                    session: Some(norte_code_wire::SessionKey::new(session)),
                    text: text.to_owned(),
                    attachments: attachments.to_vec(),
                    reasoning: None,
                    output: Vec::new(),
                    response_format: None,
                    metadata: None,
                    replay: false,
                },
            },
        )
        .await
    }

    async fn steer_message(
        &self,
        session: &str,
        text: &str,
        queue_policy: raep_types::QueuePolicy,
    ) -> Result<EventStream, ClientError> {
        self.submit_user_input_streaming(session, text, queue_policy)
            .await
    }

    async fn cancel_turn(&self, session: &str, turn: &TurnId) -> Result<(), ClientError> {
        self.cancel(session, turn).await
    }

    async fn rewind(
        &self,
        session: &str,
        to_turn_id: &str,
        inclusive: bool,
    ) -> Result<Vec<String>, ClientError> {
        self.rewind_to(session, to_turn_id, inclusive).await
    }

    async fn pin_turns(
        &self,
        session: &str,
        turn_ids: &[String],
        pinned: bool,
    ) -> Result<Vec<String>, ClientError> {
        self.set_pins(session, turn_ids, pinned).await
    }

    async fn list_jobs(&self, session: &str) -> Result<Vec<norte_code_wire::JobInfo>, ClientError> {
        self.jobs_of(session).await
    }

    async fn stop_job(
        &self,
        session: &str,
        job_id: &str,
    ) -> Result<norte_code_wire::JobInfo, ClientError> {
        self.stop(session, job_id).await
    }

    async fn set_model(
        &self,
        session: &str,
        provider: &str,
        model: &str,
    ) -> Result<EventStream, ClientError> {
        // `SESSION_CONFIGURE.agent_override` with the `model` fragment.
        let agent_override = AgentOverride {
            model: Some(ModelOverride {
                id: model.to_owned(),
                provider: None,
            }),
            provider: (!provider.is_empty()).then(|| provider.to_owned()),
            ..AgentOverride::default()
        };
        self.submit_configure(
            session,
            serde_json::to_value(agent_override).unwrap_or_default(),
        )
        .await
    }

    async fn set_reasoning(
        &self,
        session: &str,
        reasoning: norte_code_wire::Reasoning,
    ) -> Result<EventStream, ClientError> {
        let override_value = Self::reasoning_override(&reasoning);
        self.submit_configure(session, override_value).await
    }

    async fn resume(&self, session: &str) -> Result<EventStream, ClientError> {
        self.ensure_attached(session).await?;
        // No `agent_override` equivalent: resume goes through the extension
        // command as a `ClientRequestKind::Resume`.
        let request = ClientRequest {
            request_id: 0,
            kind: norte_code_wire::ClientRequestKind::Resume {
                session: norte_code_wire::SessionKey::new(session),
                replay: true,
            },
        };
        self.with_attachment(session, || self.submit_command(request.clone()))
            .await
    }

    async fn open_events(&self, session: &str) -> Result<EventStream, ClientError> {
        self.open_events_of(session).await
    }

    async fn fork_session(&self, session: &str) -> Result<SessionSummary, ClientError> {
        // `SessionFork` has no payload struct in raep-types yet, so the
        // standard frame carries the session id it forks, in the shape the
        // spec's fork request uses.
        let events = self
            .post_standard(
                session,
                FrameType::Standard(StandardFrameType::SessionFork),
                serde_json::to_value(ForkPayload {
                    session_id: session.to_owned(),
                })
                .unwrap_or(Value::Null),
            )
            .await?;
        for frame in events {
            if let Some(event) = server_event_from_frame(&frame).ok().flatten()
                && let norte_code_wire::ServerEventKind::SessionForked { .. } = event.kind
                && let Some(key) = event.session
            {
                return Ok(SessionSummary {
                    session_id: key.as_str().to_owned(),
                    ..SessionSummary::default()
                });
            }
        }
        Err(ClientError::new(
            "the server did not return the forked session",
        ))
    }

    async fn export_session(&self, session: &str) -> Result<EventStream, ClientError> {
        let frames = self
            .post_standard(
                session,
                FrameType::Standard(StandardFrameType::SessionExport),
                serde_json::to_value(ExportRequest {
                    include: ExportInclude::default(),
                })
                .unwrap_or_default(),
            )
            .await?;
        let events = frames
            .iter()
            .filter_map(|frame| server_event_from_frame(frame).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Box::pin(iter(events)))
    }

    async fn import_session(
        &self,
        session: &str,
        bundle: serde_json::Value,
    ) -> Result<EventStream, ClientError> {
        let frames = self
            .post_standard(
                session,
                FrameType::Standard(StandardFrameType::SessionImport),
                serde_json::to_value(ImportRequest { bundle }).unwrap_or_default(),
            )
            .await?;
        let events = frames
            .iter()
            .filter_map(|frame| server_event_from_frame(frame).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Box::pin(iter(events)))
    }

    async fn compact_session(&self, session: &str) -> Result<EventStream, ClientError> {
        self.ensure_attached(session).await?;
        // No `agent_override` equivalent: compact goes through the extension
        // command as `ClientRequestKind::Compact`.
        let request = ClientRequest {
            request_id: 0,
            kind: norte_code_wire::ClientRequestKind::Compact {
                session: norte_code_wire::SessionKey::new(session),
            },
        };
        self.with_attachment(session, || self.submit_command(request.clone()))
            .await
    }

    async fn list_sessions(&self) -> Result<Vec<SessionSummary>, ClientError> {
        let mut headers = HeaderMap::new();
        if let Some(token) = &self.bearer_token {
            headers.insert(AUTHORIZATION, token.clone());
        }
        let response = self
            .http
            .get(format!("{}/raep/v1/sessions", self.base_url))
            .headers(headers)
            .send()
            .await
            .map_err(|error| ClientError::new(format!("RAEP list sessions failed: {error}")))?;
        if !response.status().is_success() {
            return Err(ClientError::new(format!(
                "RAEP list sessions returned HTTP {}",
                response.status()
            )));
        }
        let body: SessionListBody = response
            .json()
            .await
            .map_err(|error| ClientError::new(format!("invalid RAEP session list: {error}")))?;
        for session in &body.sessions {
            self.remember_session_agent(session);
        }
        Ok(body.sessions)
    }

    async fn create_session(&self, title: Option<&str>) -> Result<SessionSummary, ClientError> {
        self.create_session_with_key(title, &Self::create_session_key())
            .await
    }

    async fn rename_session(&self, session: &str, title: &str) -> Result<(), ClientError> {
        let mut headers = HeaderMap::new();
        if let Some(token) = &self.bearer_token {
            headers.insert(AUTHORIZATION, token.clone());
        }
        let response = self
            .http
            .patch(format!(
                "{}/raep/v1/sessions/{}",
                self.base_url,
                percent_encode(session)
            ))
            .headers(headers)
            .json(&RenameSessionBody {
                title: title.to_owned(),
            })
            .send()
            .await
            .map_err(|error| ClientError::new(format!("RAEP rename session failed: {error}")))?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(ClientError::new("RAEP rename session was rejected"))
        }
    }

    async fn delete_session(&self, session: &str) -> Result<(), ClientError> {
        let mut headers = HeaderMap::new();
        if let Some(token) = &self.bearer_token {
            headers.insert(AUTHORIZATION, token.clone());
        }
        let response = self
            .http
            .delete(format!(
                "{}/raep/v1/sessions/{}",
                self.base_url,
                percent_encode(session)
            ))
            .headers(headers)
            .send()
            .await
            .map_err(|error| ClientError::new(format!("RAEP delete session failed: {error}")))?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(ClientError::new("RAEP delete session was rejected"))
        }
    }
}

use super::RemoteClient;
use crate::agent::{AgentClient, EventStream, SessionSummary};
use crate::decode::{percent_encode, server_event_from_frame};
use crate::error::ClientError;

/// The `SESSION_EXPORT` request: what to include in the bundle.
#[derive(serde::Serialize)]
struct ExportRequest {
    include: ExportInclude,
}

/// Everything an export can carry; the default is the text-only bundle.
#[derive(Default, serde::Serialize)]
struct ExportInclude {}

/// The `SESSION_IMPORT` request: the bundle to import.
#[derive(serde::Serialize)]
struct ImportRequest {
    bundle: Value,
}
use crate::frame::ForkPayload;

/// A session list body from the RAEP management resource.
#[derive(Debug, serde::Deserialize)]
struct SessionListBody {
    #[serde(default)]
    sessions: Vec<SessionSummary>,
}

/// A create-session request body.
#[derive(Debug, serde::Serialize)]
struct CreateSessionBody {
    agent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_override: Option<CreateAgentOverride>,
}

#[derive(Debug, serde::Serialize)]
struct CreateAgentOverride {
    model: CreateAgentModel,
    provider: String,
}

#[derive(Debug, serde::Serialize)]
struct CreateAgentModel {
    id: String,
}

/// A rename-session request body.
#[derive(Debug, serde::Serialize)]
struct RenameSessionBody {
    title: String,
}

impl RemoteClient {
    /// Creates a fresh key for retrying a single session creation.
    #[must_use]
    pub fn create_session_key() -> String {
        raep_types::FrameId::generate().to_string()
    }

    /// Creates a session using a key that can be reused after a transport failure.
    ///
    /// # Errors
    /// Returns a transport error or a refusal from the server.
    pub async fn create_session_with_key(
        &self,
        title: Option<&str>,
        key: &str,
    ) -> Result<SessionSummary, ClientError> {
        self.create_session_with_model_with_key(title, None, key)
            .await
    }

    /// Creates a session with an optional model override and a retry-safe key.
    ///
    /// # Errors
    ///
    /// Returns a transport error or a refusal from the server.
    pub async fn create_session_with_model_with_key(
        &self,
        title: Option<&str>,
        model: Option<(&str, &str)>,
        key: &str,
    ) -> Result<SessionSummary, ClientError> {
        let mut headers = HeaderMap::new();
        if let Some(token) = &self.bearer_token {
            headers.insert(AUTHORIZATION, token.clone());
        }
        headers.insert(
            "idempotency-key",
            reqwest::header::HeaderValue::from_str(key)
                .map_err(|error| ClientError::new(format!("invalid idempotency key: {error}")))?,
        );
        let response = self
            .http
            .post(format!("{}/raep/v1/sessions", self.base_url))
            .headers(headers)
            .json(&CreateSessionBody {
                agent_id: self.agent_id.clone(),
                title: title.map(str::to_owned),
                agent_override: model.map(|(provider, model)| CreateAgentOverride {
                    model: CreateAgentModel {
                        id: model.to_owned(),
                    },
                    provider: provider.to_owned(),
                }),
            })
            .send()
            .await
            .map_err(|error| ClientError::new(format!("RAEP create session failed: {error}")))?;
        let status = response.status();
        if !status.is_success() {
            return Err(ClientError::new(format!(
                "RAEP create session returned HTTP {status}"
            )));
        }
        response.json().await.map_err(|error| {
            ClientError::new(format!("invalid RAEP create session response: {error}"))
        })
    }
}

#[cfg(test)]
#[path = "../../tests/flows/session_creation.rs"]
mod tests;
