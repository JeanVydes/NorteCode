//! The trusted supervisor binds a job to its parent and declaring extension. The portable policy
//! can submit its own work, not select another user's session or operate on an arbitrary job label.
use super::{ChildLifetime, SpawnControl, SubagentOutcome, SubagentRequest, run::RunningChildJob};
use crate::service::{Service, StoredSession, model_tools::HeldEffect};
use norte::{CallId, Cancellation, Digest};
use norte_code_core::supervised_work::WorkRecord;
use norte_code_plugin_api::{
    ExtensionError,
    supervision::{ChildWork, CompletionDelivery, WorkKey, WorkReceipt},
};
use norte_code_wire::{JobState, PluginId, SessionKey};
use std::sync::Arc;

/// Called anew at completion, without preserving an originating turn or human controller.
pub(in crate::service) type CompletionAuthority =
    Arc<dyn Fn() -> Result<HeldEffect, ExtensionError> + Send + Sync>;

/// Identity of one durable claim. The untrusted extension never stores or supplies the call ID.
pub(super) struct Settlement {
    service: Arc<Service>,
    parent: SessionKey,
    owner: PluginId,
    key: WorkKey,
    call: CallId,
    notify: Option<CompletionAuthority>,
}

impl Settlement {
    // The ordinary parent receives metadata. Text is available only via an explicit grant.
    pub(super) fn notice(&self) -> String {
        format!("Supervised work `{}` has settled.", self.key.as_str())
    }
    // Never report completion from a failed/uncommitted settlement or a retired generation.
    pub(super) async fn finish(
        self,
        cancelled: bool,
        outcome: &SubagentOutcome,
    ) -> Option<CompletionAuthority> {
        let state = if cancelled {
            JobState::Killed
        } else if outcome.is_error {
            JobState::Failed
        } else {
            JobState::Completed
        };
        let Ok(_writer) = self.service.sessions.writer(&self.parent).await else {
            return None;
        };
        let Ok(mut row) = self.service.supervision_row(&self.parent) else {
            return None;
        };
        let Some(stats) = row.stats.as_mut() else {
            return None;
        };
        if !stats.supervised_work.finish(
            &self.owner,
            self.key.as_str(),
            self.call,
            state,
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
        drop(_writer);
        if cancelled { None } else { self.notify }
    }
}

impl Service {
    fn supervision_row(&self, key: &SessionKey) -> Result<StoredSession, ExtensionError> {
        self.sessions
            .read(key, |r| {
                Self::stored_session(r, key, self.workspace_root.display().to_string())
            })
            .ok_or(ExtensionError::Unavailable)
    }
    async fn publish_work_row(
        &self,
        key: &SessionKey,
        mut row: StoredSession,
    ) -> Result<(), ExtensionError> {
        self.directory
            .save_session(&row)
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        let ledger = row
            .stats
            .take()
            .ok_or(ExtensionError::Unavailable)?
            .supervised_work;
        self.sessions
            .edit(key, |r| r.durable.supervised_work = ledger)
            .ok_or(ExtensionError::Unavailable)
    }

    // Order reads/cancellation with a claim's publication and worker registration. Recheck
    // the invocation after waiting: a preceding config reload or takeover must win.
    pub(in crate::service) async fn access_plugin_work(
        &self,
        parent: &SessionKey,
        owner: &PluginId,
        key: &WorkKey,
        cancel: bool,
        authorize: impl FnOnce() -> Result<HeldEffect, ExtensionError> + Send,
    ) -> Result<Option<WorkReceipt>, ExtensionError> {
        let _writer = self
            .sessions
            .writer(parent)
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        let _grant = authorize()?;
        self.inspect_plugin_work(parent, owner, key, cancel)
    }

    pub(in crate::service) fn inspect_plugin_work(
        &self,
        parent: &SessionKey,
        owner: &PluginId,
        key: &WorkKey,
        cancel: bool,
    ) -> Result<Option<WorkReceipt>, ExtensionError> {
        let claim = self
            .sessions
            .read(parent, |r| {
                r.durable.supervised_work.get(owner, key.as_str()).cloned()
            })
            .ok_or(ExtensionError::Unavailable)?;
        let Some(claim) = claim else { return Ok(None) };
        let (state, child) = match claim.terminal {
            Some(outcome) => outcome,
            None => {
                // A daemon restart can interrupt a worker. Its claim is not proof of success
                // (or authority to relaunch); report unavailable unless a live job proves status.
                let (session, job) = self
                    .jobs
                    .active_identity_for_call(claim.call)
                    .ok_or(ExtensionError::Unavailable)?;
                if cancel {
                    self.jobs.cancel_in_session(session, &job);
                }
                (
                    JobState::Running,
                    self.child_for_tool_call(parent, &claim.call.to_string()),
                )
            }
        };
        Ok(Some(WorkReceipt {
            key: key.clone(),
            state,
            child,
        }))
    }

    pub(in crate::service) async fn submit_plugin_work(
        self: &Arc<Self>,
        parent: &SessionKey,
        owner: &PluginId,
        work: ChildWork,
        authority: Option<CompletionAuthority>,
        authorize: impl FnOnce() -> Result<HeldEffect, ExtensionError> + Send,
    ) -> Result<WorkReceipt, ExtensionError> {
        let writer = self
            .sessions
            .writer(parent)
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        let guard = authorize()?;
        let notify = match work.delivery() {
            CompletionDelivery::Collect => None,
            CompletionDelivery::NotifyParent => {
                let check = authority.ok_or(ExtensionError::Denied)?;
                drop(check()?);
                Some(check)
            }
        };
        let fingerprint = fingerprint(&work);
        let mut row = self.supervision_row(parent)?;
        let ledger = &mut row
            .stats
            .as_mut()
            .ok_or(ExtensionError::Unavailable)?
            .supervised_work;
        if let Some(existing) = ledger.get(owner, work.key().as_str()) {
            if existing.fingerprint != fingerprint {
                return Err(ExtensionError::Invalid);
            }
            return self
                .inspect_plugin_work(parent, owner, work.key(), false)?
                .ok_or(ExtensionError::Unavailable);
        }
        let call = CallId::new();
        let claim = WorkRecord {
            fingerprint,
            call,
            terminal: None,
            output: None,
        };
        if !ledger.insert(owner.clone(), work.key().as_str().into(), claim) {
            return Err(ExtensionError::TooLarge);
        }
        let (engine, _, _) = self
            .require_record(parent)
            .map_err(|_| ExtensionError::Unavailable)?;
        let permit = self
            .reserve(engine, Some(work.profile()))
            .map_err(|_| ExtensionError::Denied)?;
        let worker = self
            .jobs
            .admit_worker()
            .map_err(|_| ExtensionError::Unavailable)?;
        let cancel = Arc::new(Cancellation::new());
        let receipt = WorkReceipt {
            key: work.key().clone(),
            state: JobState::Running,
            child: None,
        };
        let end = Settlement {
            service: self.clone(),
            parent: parent.clone(),
            owner: owner.clone(),
            key: work.key().clone(),
            call,
            notify,
        };
        let request = SubagentRequest {
            prompt: work.task().into(),
            title: None,
            parent: engine,
            tool_call_id: call.to_string(),
            output_schema: None,
            lifetime: ChildLifetime::Session,
            agent_id: Some(work.profile().into()),
            context_mode: None,
            delete_after: false,
            child_started: None,
        };
        let service = self.clone();
        let key = parent.clone();
        // Once the durable transaction is admitted, a disconnect cannot split its commit
        // from starting the supervised worker. The fail path drops the same quota/worker guards.
        tokio::spawn(async move {
            let guards = (writer, guard);
            service.publish_work_row(&key, row).await?;
            let id = match service
                .jobs
                .try_start(engine, call, "supervised child", cancel.clone())
            {
                Ok(id) => id,
                Err(_) => {
                    drop(guards);
                    let failed = SubagentOutcome {
                        text: String::new(),
                        is_error: true,
                        child: None,
                        output_schema_valid: None,
                    };
                    drop(end.finish(false, &failed).await);
                    return Err(ExtensionError::Unavailable);
                }
            };
            let job = RunningChildJob::new(service.jobs.clone(), id, permit);
            let control = service.delegation_ports.spawn.clone();
            tokio::spawn(async move {
                worker
                    .run(
                        &cancel,
                        job.execute(service, control, request, &cancel, Some(end)),
                    )
                    .await;
            });
            drop(guards);
            Ok(receipt)
        })
        .await
        .map_err(|_| ExtensionError::Unavailable)?
    }
}

fn fingerprint(work: &ChildWork) -> Digest {
    // Prefix-free framing: distinct profile/task splits cannot collide by concatenation.
    let mut bytes = Vec::with_capacity(work.profile().len() + work.task().len() + 9);
    bytes.extend_from_slice(work.profile().len().to_string().as_bytes());
    bytes.push(b':');
    bytes.extend_from_slice(work.profile().as_bytes());
    bytes.extend_from_slice(work.task().as_bytes());
    bytes.push(u8::from(
        work.delivery() == CompletionDelivery::NotifyParent,
    ));
    Digest::of(&bytes)
}
