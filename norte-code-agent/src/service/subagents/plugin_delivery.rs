//! Admission for an idempotent follow-up. The child-side receipt and FIFO share one durable row.
use super::{QueueMessageError, SpawnControl};
use crate::service::{Service, model_tools::HeldEffect};
use norte::Digest;
use norte_code_core::supervised_work::{DeliveryPhase, QueuedMessage};
use norte_code_plugin_api::{
    ExtensionError,
    supervision::{WorkKey, WorkMessage},
};
use norte_code_wire::{JobState, PluginId, SessionKey};
use std::sync::Arc;

impl Service {
    pub(in crate::service) async fn send_plugin_followup(
        self: &Arc<Self>,
        parent: &SessionKey,
        owner: &PluginId,
        key: &WorkKey,
        message: &WorkMessage,
        authorize: impl Fn() -> Result<HeldEffect, ExtensionError> + Send + Sync,
    ) -> Result<(), ExtensionError> {
        drop(authorize()?);
        let (call, child) = self.settled_plugin_child(parent, owner, key)?;
        let writer = self
            .sessions
            .writer(&child)
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        let guard = authorize()?;
        let registered = self
            .children
            .get(parent, &child)
            .filter(|row| row.tool_call_id == call)
            .ok_or(ExtensionError::Denied)?;
        let mut receipts = self
            .sessions
            .read(&child, |r| {
                (r.durable.delegation.parent_client.as_ref() == Some(parent)
                    && r.durable.delegation.parent_tool_call_id.as_deref() == Some(call.as_str()))
                .then(|| r.durable.child_messages.clone())
            })
            .flatten()
            .ok_or(ExtensionError::Denied)?;
        let profile = self
            .profile_for_session(&child)
            .map_err(|_| ExtensionError::Unavailable)?;
        self.subagent_settings(parent, Some(&profile.id))
            .map_err(|_| ExtensionError::Denied)?;
        let digest = Digest::of(message.text().as_bytes());
        if let Some((previous, phase)) = receipts.get(message.id().as_str()) {
            if previous != &digest {
                return Err(ExtensionError::Invalid);
            }
            if phase == DeliveryPhase::Indeterminate {
                return Err(ExtensionError::Indeterminate);
            }
            if phase == DeliveryPhase::Queued
                && !registered
                    .pending_messages
                    .iter()
                    .any(|m| m.id() == Some(message.id().as_str()))
            {
                return Err(ExtensionError::Indeterminate);
            }
            if phase == DeliveryPhase::Queued
                && self.can_resume_accepted(parent, &child, &registered)
            {
                // This is a receipt for prior admission. A busy quota does not undo it.
                // A successful retry can wake old work but cannot append a second copy.
                let _ = self.resume_accepted(parent, &child);
            }
            return Ok(());
        }
        if registered.is_terminal()
            || registered.suspended
            || registered.turn_scoped
            || self.pending_question(&child).is_some()
        {
            return Err(ExtensionError::Denied);
        }
        if !receipts.insert(message.id().as_str(), digest) {
            return Err(ExtensionError::TooLarge);
        }
        let parent_id = self
            .require_record(parent)
            .map_err(|_| ExtensionError::Unavailable)?
            .0;
        let text = QueuedMessage::Identified {
            id: message.id().as_str().to_owned(),
            text: format!("Message from delegator:\n{}", message.text()),
        };
        let (pending, permit) = registered
            .proposed_queue(text, || self.reserve(parent_id, Some(&profile.id)))
            .map_err(|e| match e {
                QueueMessageError::ByteLimit | QueueMessageError::MessageLimit => {
                    ExtensionError::TooLarge
                }
                QueueMessageError::ReviewRequired => ExtensionError::Indeterminate,
                _ => ExtensionError::Denied,
            })?;
        let service = self.clone();
        let parent = parent.clone();
        // Do not cancel a half-committed admission if the original caller goes away.
        tokio::spawn(async move {
            let _guards = (writer, guard);
            service
                .save_proposed_child_queue(&child, &pending, Some(receipts))
                .await
                .map_err(|_| ExtensionError::Unavailable)?;
            service
                .children
                .publish_queue(&parent, &child, pending, permit.is_some())
                .map_err(|_| ExtensionError::Unavailable)?;
            service.start_accepted_child_message(&parent, &child, permit);
            Ok(())
        })
        .await
        .map_err(|_| ExtensionError::Unavailable)?
    }

    // An unsettled, failed or cancelled claim cannot authorize later messages.
    fn settled_plugin_child(
        &self,
        parent: &SessionKey,
        owner: &PluginId,
        key: &WorkKey,
    ) -> Result<(String, SessionKey), ExtensionError> {
        self.sessions
            .read(parent, |r| {
                let work = r.durable.supervised_work.get(owner, key.as_str())?;
                let (JobState::Completed, Some(child)) = work.terminal.as_ref()? else {
                    return None;
                };
                Some((work.call.to_string(), child.clone()))
            })
            .flatten()
            .ok_or(ExtensionError::Denied)
    }
}
