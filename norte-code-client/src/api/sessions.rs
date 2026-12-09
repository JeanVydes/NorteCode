use super::endpoint::{CreateSessionRequest, RenameSessionRequest};
use super::types::{ChildSessionListResponse, SessionListResponse};
use super::{ApiError, Endpoint, RestClient};

impl RestClient {
    /// The sessions the principal can see.
    ///
    /// # Errors
    ///
    /// Returns the transport error or an answer the shape does not describe.
    pub async fn sessions(&self) -> Result<Vec<norte_code_wire::SessionSummary>, ApiError> {
        Ok(self
            .execute::<SessionListResponse>(Endpoint::Sessions)
            .await?
            .sessions)
    }

    /// The children of a session.
    ///
    /// # Errors
    ///
    /// Returns the transport error or an answer the shape does not describe.
    pub async fn child_sessions(
        &self,
        session: &str,
    ) -> Result<Vec<norte_code_wire::ChildSessionSummary>, ApiError> {
        Ok(self
            .execute::<ChildSessionListResponse>(Endpoint::ChildSessions { id: session })
            .await?
            .children)
    }

    /// Creates a session, optionally pinned to a model from its first turn.
    ///
    /// # Errors
    ///
    /// Returns the transport error or an answer the shape does not describe.
    pub async fn create_session(
        &self,
        agent_id: &str,
        title: Option<&str>,
        model: Option<(&str, &str)>,
    ) -> Result<norte_code_wire::SessionSummary, ApiError> {
        let agent_override =
            model.map(|(provider, id)| norte_code_wire::overrides::AgentOverride {
                model: Some(norte_code_wire::overrides::ModelOverride {
                    id: id.to_owned(),
                    provider: None,
                }),
                provider: Some(provider.to_owned()),
                ..norte_code_wire::overrides::AgentOverride::default()
            });
        self.execute(Endpoint::CreateSession(CreateSessionRequest {
            agent_id: agent_id.to_owned(),
            title: title.map(str::to_owned),
            agent_override,
        }))
        .await
    }

    /// Starts a session with user-level instructions held only by the running host.
    ///
    /// # Errors
    ///
    /// Returns an error if the selected base profile or overlay is rejected.
    pub async fn create_ephemeral_session(
        &self,
        agent_id: &str,
        persona: norte_code_wire::overrides::EphemeralAgent,
    ) -> Result<norte_code_wire::SessionSummary, ApiError> {
        self.execute(Endpoint::CreateSession(CreateSessionRequest {
            agent_id: agent_id.to_owned(),
            title: None,
            agent_override: Some(norte_code_wire::overrides::AgentOverride {
                ephemeral_agent: Some(persona),
                ..Default::default()
            }),
        }))
        .await
    }

    /// Renames a session.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn rename_session(&self, session: &str, title: &str) -> Result<(), ApiError> {
        self.execute_empty(Endpoint::RenameSession {
            id: session,
            request: RenameSessionRequest {
                title: title.to_owned(),
            },
        })
        .await
    }

    /// Deletes a session and everything keyed by it.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn delete_session(&self, session: &str) -> Result<(), ApiError> {
        self.execute_empty(Endpoint::DeleteSession { id: session })
            .await
    }

    /// Clears all persisted session and operational data on the service.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn clear_data(&self) -> Result<(), ApiError> {
        self.execute_empty(Endpoint::ClearData).await
    }
}
