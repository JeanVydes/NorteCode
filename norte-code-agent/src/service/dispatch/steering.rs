//! Deliver a steering input to the active turn or start a named successor.
use crate::service::steering::Steered;
use crate::service::{Service, ServiceError, SteerOutcome, turn::media::unsupported_attachment};
use norte_code_wire::SessionKey;
use std::sync::{Arc, atomic::Ordering};
impl Service {
    /// Delivers a steering message: it joins the turn in flight, or starts one.
    ///
    /// The durable copy stays in the session until the engine reports that it
    /// applied the message, so a crash cannot lose it. When no turn is running
    /// the message becomes a turn's input instead of a steer.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::UnknownSession`] when the session does not
    /// exist, [`ServiceError::Unsupported`] when a busy session has no model
    /// configured, [`ServiceError::SessionBusy`] when the session's pending
    /// steers are full, the [`ServiceError::Norte`] wrapping of the media
    /// refusal when a steer carries a part the model cannot accept (or a blob
    /// the store does not hold), and the [`ServiceError::Norte`] wrapping of
    /// the submission failure when the message starts its own turn and that
    /// turn cannot start.
    pub async fn steer_input(
        self: &Arc<Self>,
        request_id: u64,
        key: &SessionKey,
        turn_id: &str,
        text: String,
        attachments: Vec<norte_code_wire::Attachment>,
    ) -> Result<SteerOutcome, ServiceError> {
        let (nid, spec, _) = self.require_record(key)?;
        let busy = self.turns.busy(key);
        if !busy {
            let stream = self
                .submit_named_input(
                    norte_code_wire::ClientRequest {
                        request_id,
                        kind: norte_code_wire::ClientRequestKind::SendMessage {
                            session: Some(key.clone()),
                            text,
                            attachments,
                            reasoning: None,
                            output: Vec::new(),
                            response_format: None,
                            metadata: None,
                            replay: false,
                        },
                    },
                    norte_code_core::session_stats::PublicTurnId::new(turn_id.to_owned())
                        .map_err(|e| ServiceError::History(e.to_string()))?,
                )
                .await?;
            return Ok(SteerOutcome::Started(stream));
        }
        // A message with media can only join a request the model can carry it
        // in, and the interceptor holds no blob store: the parts are resolved
        // now, while there is still time to refuse.
        let spec = spec
            .filter(|spec| !spec.model.trim().is_empty())
            .ok_or(ServiceError::NoModelConfigured)?;
        if let Some((_, message)) = unsupported_attachment(&spec.capabilities, &attachments) {
            return Err(ServiceError::Norte(norte::Error::InvalidInput(message)));
        }
        let mut parts = Vec::with_capacity(attachments.len());
        for attachment in &attachments {
            match self.media_part(attachment).await {
                Ok(Some(media)) => parts.push(media),
                Ok(None) => {}
                Err(error) => return Err(ServiceError::Norte(norte::Error::InvalidInput(error))),
            }
        }
        // The id names the sender: a person's own message is `user:<id>`, so a
        // client can tell it from what the host injected and not announce a
        // message the person already sees.
        let id = if turn_id.is_empty() {
            format!("user:{}", uuid::Uuid::new_v4())
        } else if turn_id.starts_with("user:") {
            turn_id.to_owned()
        } else {
            format!("user:{turn_id}")
        };
        let steered =
            Steered::new(id, text, parts, attachments).from(norte_code_wire::MessageOrigin::User);
        {
            self.sessions
                .require_mut(key, |record| -> Result<_, ServiceError> {
                    if record.live.pending_steers.len()
                        >= self.max_queued_inputs.load(Ordering::Relaxed)
                    {
                        return Err(ServiceError::SessionBusy);
                    }
                    record.live.pending_steers.push(steered.clone());

                    Ok(())
                })??;
        }
        self.persist(key).await?;
        self.steering.push(nid, steered.clone());
        // The turn may have ended between the busy check and the push, which
        // would strand the message with no request left to join. When the lock
        // is free again the message is reclaimed: its durable copy goes first,
        // so a turn starting later has nothing to re-queue, and one that took
        // the message already reports it as applied. The guard is dropped
        // before the submit: the new turn takes the lock itself.
        let free = !self.turns.busy(key);
        if free {
            self.clear_applied_steers(key, std::slice::from_ref(&steered))
                .await;
            let Some(claimed) = self.steering.take_if_pending(nid, &steered.id) else {
                return Ok(SteerOutcome::Injected);
            };
            let stream = self
                .submit_named_input(
                    norte_code_wire::ClientRequest {
                        request_id,
                        kind: norte_code_wire::ClientRequestKind::SendMessage {
                            session: Some(key.clone()),
                            text: claimed.text,
                            attachments: claimed.attachments,
                            reasoning: None,
                            output: Vec::new(),
                            response_format: None,
                            metadata: None,
                            replay: false,
                        },
                    },
                    norte_code_core::session_stats::PublicTurnId::new(turn_id.to_owned())
                        .map_err(|e| ServiceError::History(e.to_string()))?,
                )
                .await?;
            return Ok(SteerOutcome::Started(stream));
        }
        Ok(SteerOutcome::Injected)
    }
}
