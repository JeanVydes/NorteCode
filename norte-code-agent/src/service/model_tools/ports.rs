//! A single implementation of bounded reads and guarded CAS, shared by controller and model
//! invocations. The trust boundary which admitted the invocation supplies fresh authority.
use super::super::Service;
use norte_code_plugin_api::{
    ExtensionError, HistoryWindowCursor, HistoryWindowReply, PluginCapability, PluginId,
    SessionObservation, SessionOperations, StateSnapshot, StateValue,
};
use norte_code_wire::{
    HISTORY_PAGE_MAX_ITEMS, HistoryWindowRequest, HistoryWindowVersion, SessionKey,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

/// The opaque guard keeps the final effect admitted until durable publication completes.
pub type HeldEffect = Box<dyn Send + 'static>;
/// A host-owned check on the same original identity, generation and effective policy.
pub type AdmitOperation<'a> =
    Box<dyn Fn(Option<PluginCapability>) -> Result<HeldEffect, ExtensionError> + Send + Sync + 'a>;
/// Observation port of this invocation, already scoped to one logical session.
pub type ObserveOperation<'a> = Box<
    dyn Fn(
            Option<u64>,
        )
            -> Pin<Box<dyn Future<Output = Result<SessionObservation, ExtensionError>> + Send + 'a>>
        + Send
        + Sync
        + 'a,
>;

/// No method accepts caller-selected principals, plugin IDs, session IDs, or storage handles.
pub struct BoundSessionOperations<'a> {
    service: Arc<Service>,
    session: SessionKey,
    owner: PluginId,
    admit: AdmitOperation<'a>,
    observe: Option<ObserveOperation<'a>>,
    budget: AtomicUsize,
    completion_authority: Option<super::super::subagents::plugin_work::CompletionAuthority>,
}
impl<'a> BoundSessionOperations<'a> {
    /// Constructed by trusted host code, never by the public plugin interface.
    #[must_use]
    pub fn new(
        service: Arc<Service>,
        session: SessionKey,
        owner: PluginId,
        admit: AdmitOperation<'a>,
        observe: Option<ObserveOperation<'a>>,
    ) -> Self {
        Self {
            service,
            session,
            owner,
            admit,
            observe,
            budget: AtomicUsize::new(32),
            completion_authority: None,
        }
    }
    /// Supply a detached, revocable authorization check, without retaining a controller or a turn.
    #[must_use]
    pub fn with_completion_authority(
        mut self,
        authorize: impl Fn() -> Result<HeldEffect, ExtensionError> + Send + Sync + 'static,
    ) -> Self {
        self.completion_authority = Some(Arc::new(authorize));
        self
    }
    /// Rejects if the outer invocation's original binding no longer exists.
    ///
    /// # Errors
    /// Returns a typed revocation or denial; does not consume an operation.
    pub fn check(&self) -> Result<(), ExtensionError> {
        drop((self.admit)(None)?);
        Ok(())
    }
    fn charge(&self) -> Result<(), ExtensionError> {
        let mut remaining = self.budget.load(Ordering::Relaxed);
        loop {
            let next = remaining.checked_sub(1).ok_or(ExtensionError::TooLarge)?;
            match self.budget.compare_exchange_weak(
                remaining,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Ok(()),
                Err(actual) => remaining = actual,
            }
        }
    }
}
#[async_trait::async_trait]
impl SessionOperations for BoundSessionOperations<'_> {
    fn supervised_jobs(
        &self,
    ) -> Result<&dyn norte_code_plugin_api::supervision::SupervisedJobs, ExtensionError> {
        drop((self.admit)(Some(PluginCapability::SuperviseJobs))?);
        Ok(self)
    }
    async fn history(
        &self,
        cursor: Option<HistoryWindowCursor>,
        limit: u64,
    ) -> Result<HistoryWindowReply, ExtensionError> {
        self.charge()?;
        let cap = Some(PluginCapability::ReadHistory);
        drop((self.admit)(cap)?);
        if !(1..=HISTORY_PAGE_MAX_ITEMS).contains(&limit) {
            return Err(ExtensionError::Invalid);
        }
        let page = self
            .service
            .transcript_window(
                &self.session,
                HistoryWindowRequest {
                    pagination: HistoryWindowVersion::ItemsV2,
                    cursor,
                    limit,
                    include_rewound: false,
                },
            )
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        drop((self.admit)(cap)?);
        Ok(page)
    }
    async fn observe(&self, after: Option<u64>) -> Result<SessionObservation, ExtensionError> {
        self.charge()?;
        let cap = Some(PluginCapability::ObserveSession);
        drop((self.admit)(cap)?);
        let next = self.observe.as_ref().ok_or(ExtensionError::Unavailable)?(after).await?;
        drop((self.admit)(cap)?);
        Ok(next)
    }
    async fn state(&self) -> Result<StateSnapshot, ExtensionError> {
        self.charge()?;
        let _guard = (self.admit)(Some(PluginCapability::ReadState))?;
        self.service.extension_state(&self.session, &self.owner)
    }
    async fn compare_exchange(
        &self,
        expected: u64,
        value: StateValue,
    ) -> Result<StateSnapshot, ExtensionError> {
        self.charge()?;
        let cap = Some(PluginCapability::WriteState);
        drop((self.admit)(cap)?);
        self.service
            .compare_extension_state(&self.session, &self.owner, expected, value, || {
                (self.admit)(cap)
            })
            .await
    }
}

#[async_trait::async_trait]
impl norte_code_plugin_api::supervision::SupervisedJobs for BoundSessionOperations<'_> {
    async fn submit(
        &self,
        work: norte_code_plugin_api::supervision::ChildWork,
    ) -> Result<norte_code_plugin_api::supervision::WorkReceipt, ExtensionError> {
        self.charge()?;
        self.service
            .submit_plugin_work(
                &self.session,
                &self.owner,
                work,
                self.completion_authority.clone(),
                || (self.admit)(Some(PluginCapability::SuperviseJobs)),
            )
            .await
    }
    async fn keys(
        &self,
        after: Option<&norte_code_plugin_api::supervision::WorkKey>,
    ) -> Result<Vec<norte_code_plugin_api::supervision::WorkKey>, ExtensionError> {
        use norte_code_plugin_api::supervision::WorkKey;
        self.charge()?;
        let _guard = (self.admit)(Some(PluginCapability::SuperviseJobs))?;
        self.service
            .sessions
            .read(&self.session, |record| {
                record
                    .durable
                    .supervised_work
                    .keys_after(&self.owner, after.map(WorkKey::as_str))
                    .take(16)
                    .map(WorkKey::new)
                    .collect()
            })
            .ok_or(ExtensionError::Unavailable)?
    }
    async fn status(
        &self,
        key: &norte_code_plugin_api::supervision::WorkKey,
    ) -> Result<Option<norte_code_plugin_api::supervision::WorkReceipt>, ExtensionError> {
        self.charge()?;
        self.service
            .access_plugin_work(&self.session, &self.owner, key, false, || {
                (self.admit)(Some(PluginCapability::SuperviseJobs))
            })
            .await
    }
    async fn result(
        &self,
        key: &norte_code_plugin_api::supervision::WorkKey,
    ) -> Result<Option<norte_code_plugin_api::supervision::WorkOutput>, ExtensionError> {
        self.charge()?;
        let _guard = (self.admit)(Some(PluginCapability::ReadWorkResult))?;
        self.service
            .sessions
            .read(&self.session, |record| {
                record
                    .durable
                    .supervised_work
                    .get(&self.owner, key.as_str())
                    .and_then(|work| work.output.clone())
            })
            .ok_or(ExtensionError::Unavailable)
    }
    async fn message(
        &self,
        key: &norte_code_plugin_api::supervision::WorkKey,
        message: norte_code_plugin_api::supervision::WorkMessage,
    ) -> Result<(), ExtensionError> {
        self.charge()?;
        self.service
            .send_plugin_followup(&self.session, &self.owner, key, &message, || {
                let job = (self.admit)(Some(PluginCapability::SuperviseJobs))?;
                let send = (self.admit)(Some(PluginCapability::MessageChildWork))?;
                Ok(Box::new((job, send)))
            })
            .await
    }
    async fn cancel(
        &self,
        key: &norte_code_plugin_api::supervision::WorkKey,
    ) -> Result<norte_code_plugin_api::supervision::WorkReceipt, ExtensionError> {
        self.charge()?;
        self.service
            .access_plugin_work(&self.session, &self.owner, key, true, || {
                (self.admit)(Some(PluginCapability::SuperviseJobs))
            })
            .await?
            .ok_or(ExtensionError::Invalid)
    }
}
