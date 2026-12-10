//! Pair HTTP commands and the event stream under the same controller identity.
use super::RestClient;
use crate::{ClientError, RemoteClient};

impl RestClient {
    /// Start a stream client for an already selected session and agent. It uses
    /// the same controller identity and credentials as this command client.
    ///
    /// # Errors
    /// Returns an error when the stream transport cannot accept its configuration.
    pub fn streaming_companion(
        &self,
        session: &str,
        agent: &str,
    ) -> Result<RemoteClient, ClientError> {
        let client = RemoteClient::new(
            self.base_url.clone(),
            self.bearer_token(),
            Some(session.to_owned()),
        )?
        .with_agent_id(agent)
        .with_client_id(self.client_id.clone());
        client.set_session_agent(session, agent);
        Ok(client)
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/client_identity.rs"]
mod tests;
