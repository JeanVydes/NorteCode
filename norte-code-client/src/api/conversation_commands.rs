/// The client name a Norte Code client advertises when it attaches.
pub const CLIENT_NAME: &str = "norte-code";

use super::field;
use raep_types::{FrameType, StandardFrameType, TurnId};

use super::shared::accepted;
use super::{ApiError, Endpoint, PromptSubmission, RestClient};

/// Manual compaction waits for the summary model call to finish before the
/// host can answer. The normal REST timeout is too short for that operation.
const COMPACTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

impl RestClient {
    /// Sends a user message on the session's open stream.
    ///
    /// Text-only prompts take the plain form; anything with attachments goes
    /// as content parts, with the text as the first part so the order the
    /// person wrote survives. The return value names this input only when the
    /// host reports a matching admitted turn. An accepted steering command
    /// or an acknowledgment without a turn receipt returns `None`; it is
    /// not evidence of a new turn or delivery to inference.
    ///
    /// # Errors
    ///
    /// Returns the transport error or the reason the host refused.
    pub async fn send_prompt(
        &self,
        session: &str,
        text: Option<&str>,
        content: Option<Vec<norte_code_wire::UserInputPart>>,
        replaces_turn_id: Option<&str>,
        queue_mode: &str,
    ) -> Result<Option<TurnId>, ApiError> {
        self.submit_prompt(session, text, content, replaces_turn_id, queue_mode)
            .await
            .map(|submission| submission.admitted_id().cloned())
    }

    /// Posts once and retains the exact identity to reconcile with the live stream.
    /// A successful HTTP acknowledgment alone is not proof of turn admission.
    ///
    /// # Errors
    /// Returns a transport, validation, or command rejection error.
    pub async fn submit_prompt(
        &self,
        session: &str,
        text: Option<&str>,
        content: Option<Vec<norte_code_wire::UserInputPart>>,
        replaces_turn_id: Option<&str>,
        queue_mode: &str,
    ) -> Result<PromptSubmission, ApiError> {
        let turn_id = TurnId::generate();
        let (prompt, content) = match (text, content) {
            (Some(text), Some(mut parts)) => {
                parts.insert(0, norte_code_wire::UserInputPart::text(text.to_owned()));
                (None, Some(parts))
            }
            other => other,
        };
        let request = super::types::UserInputRequest::build(
            prompt.map(str::to_owned),
            content,
            replaces_turn_id.map(str::to_owned),
            replaces_turn_id.is_none().then(|| queue_mode.to_owned()),
        )
        .ok_or_else(|| {
            ApiError::InvalidResponse("A message needs text or an attachment.".to_owned())
        })?;
        let mut frame = Self::frame(
            session,
            FrameType::Standard(StandardFrameType::UserInput),
            &request,
        )?;
        frame.turn_id = Some(turn_id.clone());
        let response = self.post_command(session, &frame).await?;
        let mut receipt = PromptSubmission::pending(session, turn_id.clone());
        for answer in &response.events {
            if answer.session_id != session
                || answer.turn_id.as_ref() != Some(&turn_id)
                || answer.kind != FrameType::Standard(StandardFrameType::UserInputAccepted)
            {
                continue;
            }
            if let Some(event) = crate::decode_frame(answer)
                .map_err(|error| ApiError::InvalidResponse(error.to_string()))?
                && receipt.observe_acceptance(&event)
            {
                break;
            }
        }
        accepted(response, "The message was rejected.")?;
        Ok(receipt)
    }

    /// Rewinds a session to a turn and reports which turns were dropped.
    ///
    /// # Errors
    ///
    /// Returns the transport error or the reason the host refused.
    pub async fn rewind(
        &self,
        session: &str,
        to_turn_id: &str,
        inclusive: bool,
    ) -> Result<Vec<String>, ApiError> {
        let frame = Self::frame(
            session,
            FrameType::Standard(StandardFrameType::SessionRewind),
            &norte_code_wire::RewindRequest {
                to_turn_id: to_turn_id.to_owned(),
                inclusive,
                cancel_pending: false,
                workspace: Some(norte_code_wire::RewindWorkspace::Keep),
            },
        )?;
        let response = self.post_command(session, &frame).await?;
        Ok(response
            .events
            .iter()
            .filter_map(|event| crate::decode_frame(event).ok().flatten())
            .find_map(|decoded| match decoded.event.kind {
                norte_code_wire::ServerEventKind::HistoryRewound(rewound) => {
                    Some(rewound.rewound_turn_ids)
                }
                _ => None,
            })
            .unwrap_or_default())
    }

    /// Forks a session, optionally at a turn, and returns the new session id.
    ///
    /// # Errors
    ///
    /// Returns the transport error or the reason the host refused.
    pub async fn fork(
        &self,
        session: &str,
        from_turn_id: Option<&str>,
        title: Option<&str>,
    ) -> Result<String, ApiError> {
        let frame = Self::frame(
            session,
            FrameType::Standard(StandardFrameType::SessionFork),
            &norte_code_wire::ForkRequest {
                session_id: None,
                from_turn_id: from_turn_id.map(str::to_owned),
                title: title.map(str::to_owned),
                inclusive: None,
                carry_usage: None,
                agent_id: None,
                include: Some(norte_code_wire::ForkInclude::default()),
            },
        )?;
        let response = self.post_command(session, &frame).await?;
        response
            .events
            .iter()
            .filter_map(|event| crate::decode_frame(event).ok().flatten())
            .find(|decoded| {
                matches!(
                    decoded.event.kind,
                    norte_code_wire::ServerEventKind::SessionForked { .. }
                )
            })
            .and_then(|decoded| {
                decoded
                    .event
                    .session
                    .map(|session| session.as_str().to_owned())
            })
            .ok_or_else(|| {
                ApiError::InvalidResponse(
                    "The server did not return the forked session.".to_owned(),
                )
            })
    }

    /// Compacts a session now.
    ///
    /// # Errors
    ///
    /// Returns the transport error or the reason the host refused.
    pub async fn compact(&self, session: &str) -> Result<(), ApiError> {
        let frame = Self::frame(
            session,
            FrameType::Standard(StandardFrameType::SessionCompact),
            &norte_code_wire::SessionCompactRequest {
                strategy: norte_code_wire::CompactStrategy::Summarize,
                keep_last_turns: None,
                instructions: None,
                trigger: norte_code_wire::CompactTrigger::Manual,
            },
        )?;
        self.post_frame_at(
            Endpoint::SessionCommands { id: session },
            &frame,
            Some(COMPACTION_TIMEOUT),
        )
        .await
        .map(|_| ())
    }

    /// Pins or unpins turns so compaction keeps them verbatim.
    ///
    /// # Errors
    ///
    /// Returns the transport error or the reason the host refused.
    pub async fn pin_turns(
        &self,
        session: &str,
        turn_ids: &[String],
        pinned: bool,
    ) -> Result<Vec<String>, ApiError> {
        let frame = Self::frame(
            session,
            FrameType::Standard(StandardFrameType::ContextPin),
            &super::types::PinRequest { turn_ids, pinned },
        )?;
        let response = self.post_command(session, &frame).await?;
        Ok(response
            .events
            .iter()
            .find(|event| event.kind == FrameType::Standard(StandardFrameType::ContextUpdated))
            .and_then(|event| field(&event.payload, "pinned_turn_ids").as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect())
    }
}
