// Expected result publication and notification for one authorized claim.
use super::{
    CompletionAuthority, ExtensionError, JobState, PluginId, Service, SessionKey, Settlement,
    SubagentOutcome, WorkKey, WorkReceipt,
};

impl Settlement {
    // The ordinary parent receives metadata. Text is available only via an explicit grant.
    pub(in crate::service::subagents) fn notice(&self) -> String {
        format!("Supervised work `{}` has settled.", self.key.as_str())
    }
    // Never report completion from a failed/uncommitted settlement or a retired generation.
    pub(in crate::service::subagents) async fn finish(
        self,
        cancelled: bool,
        outcome: &SubagentOutcome,
    ) -> Option<CompletionAuthority> {
        let terminal = if cancelled {
            JobState::Killed
        } else if outcome.is_error {
            JobState::Failed
        } else {
            JobState::Completed
        };
        let writer = self.service.sessions.writer(&self.parent).await.ok()?;
        let mut row = self.service.supervision_row(&self.parent).ok()?;
        let stats = row.stats.as_mut()?;
        if !stats.supervised_work.finish(
            &self.owner,
            self.key.as_str(),
            self.call,
            terminal,
            outcome.child.clone(),
            (!cancelled && !outcome.is_error && outcome.child.is_some())
                .then(|| norte_code_wire::plugin_state::WorkOutput::capture(&outcome.text)),
        ) {
            return None;
        }
        if self
            .service
            .publish_work_row(&self.parent, row)
            .await
            .is_err()
        {
            tracing::warn!("supervised completion unavailable; parent notification withheld");
            return None;
        }
        drop(writer);
        if cancelled { None } else { self.notify }
    }
}

impl Service {
    // Caller holds the parent writer and cancellation grant. Waiting proves no claim was made.
    pub(in crate::service::subagents::plugin_work) async fn cancel_waiting_recipe(
        &self,
        parent: &SessionKey,
        owner: &PluginId,
        key: &WorkKey,
    ) -> Result<Option<WorkReceipt>, ExtensionError> {
        let mut row = self.supervision_row(parent)?;
        let ledger = &mut row
            .stats
            .as_mut()
            .ok_or(ExtensionError::Unavailable)?
            .supervised_work;
        let Some(call) = ledger
            .get(owner, key.as_str())
            .filter(|c| c.waiting_recipe)
            .map(|c| c.call)
        else {
            return Ok(None);
        };
        if !ledger.finish(owner, key.as_str(), call, JobState::Killed, None, None) {
            return Err(ExtensionError::Unavailable);
        }
        self.publish_work_row(parent, row).await?;
        self.subagent_gate.notify_change();
        Ok(Some(WorkReceipt {
            key: key.clone(),
            state: JobState::Killed,
            child: None,
        }))
    }
}
