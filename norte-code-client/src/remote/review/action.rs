//! Private extension actions use the already authenticated, revocable controller transport.
use super::{ApprovalReview, ClientError, err};
use norte_code_wire::{ClientRequestKind, PluginCommandCompleted, ServerEventKind, SessionKey};

impl ApprovalReview {
    /// Invokes one registered scoped plugin action in the session of this controller.
    /// No takeover, legacy fallback, network retry or publication to observers is performed.
    ///
    /// # Errors
    /// Refuses a withdrawn controller, ungranted action, an oversized reply or a mismatched receipt.
    pub async fn run_plugin_action(
        &self,
        command: &str,
        arguments: Vec<String>,
    ) -> Result<String, ClientError> {
        Ok(self
            .run_plugin_action_result(command, arguments)
            .await?
            .message)
    }

    /// Invokes an action and retains its optional, controller-private presentation.
    ///
    /// # Errors
    /// Rejects uncorrelated, public or invalid receipts and never retries a mutation.
    pub async fn run_plugin_action_result(
        &self,
        command: &str,
        arguments: Vec<String>,
    ) -> Result<PluginCommandCompleted, ClientError> {
        self.private_result(
            ClientRequestKind::RunCommand {
                session: SessionKey::new(&self.session),
                command: command.to_owned(),
                arguments,
            },
            Some(command),
        )
        .await
    }

    /// Accepts one user-selected opaque ticket from a presentation on this same controller.
    ///
    /// # Errors
    /// Refuses expired offers; delivery timeout is uncertain and is never retried automatically.
    pub async fn activate_plugin_action(
        &self,
        ticket: raep_types::FrameId,
    ) -> Result<PluginCommandCompleted, ClientError> {
        self.private_result(
            ClientRequestKind::ActivatePluginAction {
                session: SessionKey::new(&self.session),
                ticket,
            },
            None,
        )
        .await
    }

    async fn private_result(
        &self,
        request: ClientRequestKind,
        expected: Option<&str>,
    ) -> Result<PluginCommandCompleted, ClientError> {
        let frame = crate::RestClient::command_frame(Some(&self.session), request)
            .map_err(|_| err("invalid scoped command"))?;
        let endpoint = self
            .endpoint
            .join("commands")
            .map_err(|_| err("invalid action endpoint"))?;
        let reply = self
            .http
            .post(endpoint)
            .headers(self.headers.clone())
            .json(&frame)
            .send()
            .await
            .map_err(|_| err("action delivery uncertain; check state before retrying"))?;
        if reply.status() != reqwest::StatusCode::ACCEPTED {
            return Err(err("scoped command refused or unavailable"));
        }
        let bytes = crate::api::response::bounded_bytes(reply, super::MAX_RESPONSE)
            .await
            .map_err(|_| err("invalid private action reply"))?;
        let response: crate::api::CommandResponse =
            serde_json::from_slice(&bytes).map_err(|_| err("invalid action receipt"))?;
        let [only] = response.events.as_slice() else {
            return Err(err("expected one private action receipt"));
        };
        if !response.accepted
            || only.seq.is_some()
            || only.reference.as_ref() != Some(&frame.id)
            || only.session_id != self.session
        {
            return Err(err("uncorrelated private action receipt"));
        }
        match crate::decode_frame(only)
            .ok()
            .flatten()
            .map(|event| event.event.kind)
        {
            Some(ServerEventKind::PluginCommandCompleted(result))
                if expected.is_none_or(|name| result.command == name) =>
            {
                Ok(result)
            }
            _ => Err(err("wrong private action receipt")),
        }
    }
}
