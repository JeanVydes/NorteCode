//! Operations bound to the resident action and authenticated controller, not caller-selected IDs.
use super::{
    HostError, NorteCodeRaepHost, Service, ServiceFailure, frame_type_for_event, now_millis,
};
use norte_code_plugin_api::{
    ExtensionError, HistoryWindowCursor, HistoryWindowReply, PluginCapability, PluginId,
    SessionObservation, SessionOperations, StateSnapshot, StateValue,
};
use norte_code_plugin_host::{EffectPermit, GenerationLease, PreparedAction};
use norte_code_wire::{HistoryWindowRequest, HistoryWindowVersion, SessionKey};
use raep_types::{Envelope, FrameId};
use serde_json::Value;
use std::{collections::BTreeSet, sync::Arc};

mod observation;
mod projection;

struct Operations<'a> {
    host: &'a NorteCodeRaepHost,
    service: Arc<Service>,
    session: SessionKey,
    owner: PluginId,
    generation: GenerationLease,
    declared: BTreeSet<PluginCapability>,
    revision: u64,
    remaining: std::sync::atomic::AtomicUsize,
    principal: &'a str,
    proof: uuid::Uuid,
}

impl Operations<'_> {
    fn charge(&self) -> Result<(), ExtensionError> {
        use std::sync::atomic::Ordering;
        let mut current = self.remaining.load(Ordering::Relaxed);
        loop {
            let next = current.checked_sub(1).ok_or(ExtensionError::TooLarge)?;
            match self.remaining.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Ok(()),
                Err(actual) => current = actual,
            }
        }
    }

    // Admission of an effect is ordered with publication of new plugin generations.
    // The controller check is repeated under the session writer for a durable mutation.
    fn admit(&self, cap: Option<PluginCapability>) -> Result<EffectPermit, ExtensionError> {
        self.host
            .leases
            .authorize(self.session.as_str(), self.principal, self.proof, || {
                let permit = self.generation.admit()?;
                if self.revision != self.service.configuration_revision() {
                    return Err(ExtensionError::Revoked);
                }
                if cap.is_some_and(|cap| {
                    !self.declared.contains(&cap)
                        || !self.service.permits_extension_operation(
                            &self.session,
                            &self.owner,
                            cap,
                            self.revision,
                        )
                }) {
                    return Err(ExtensionError::Denied);
                }
                Ok(permit)
            })
            .ok_or(ExtensionError::Revoked)?
    }

    fn check(&self, cap: Option<PluginCapability>) -> Result<(), ExtensionError> {
        drop(self.admit(cap)?);
        Ok(())
    }
}

#[async_trait::async_trait]
impl SessionOperations for Operations<'_> {
    async fn submit_fixed_recipe(
        &self,
        recipe: &norte_code_plugin_api::supervision::RecipeId,
        key: &norte_code_plugin_api::supervision::WorkKey,
    ) -> Result<norte_code_plugin_api::supervision::FixedReceipt, ExtensionError> {
        self.charge()?;
        self.check(Some(PluginCapability::SuperviseJobs))?;
        let controller = self
            .host
            .leases
            .controller_withdrawn(self.session.as_str(), self.principal, self.proof)
            .ok_or(ExtensionError::Revoked)?;
        let generation = self.generation.withdrawn();
        let registry = Arc::downgrade(&self.host.leases);
        let service = Arc::downgrade(&self.service);
        let (parent, owner, lease, principal, proof, revision) = (
            self.session.clone(),
            self.owner.clone(),
            self.generation.clone(),
            self.principal.to_owned(),
            self.proof,
            self.revision,
        );
        let auth = Arc::new(move || {
            let registry = registry.upgrade().ok_or(ExtensionError::Revoked)?;
            registry
                .authorize(parent.as_str(), &principal, proof, || {
                    let permit = lease.admit()?;
                    let service = service.upgrade().ok_or(ExtensionError::Revoked)?;
                    if !service.permits_extension_operation(
                        &parent,
                        &owner,
                        PluginCapability::SuperviseJobs,
                        revision,
                    ) || service.configuration_revision() != revision
                    {
                        return Err(ExtensionError::Revoked);
                    }
                    Ok(Box::new(permit) as Box<dyn Send>)
                })
                .ok_or(ExtensionError::Revoked)?
        });
        self.service
            .submit_configured_recipe(
                &self.session,
                self.owner.clone(),
                recipe,
                key.clone(),
                auth,
                async move {
                    tokio::select! { () = controller => {}, () = generation => {} }
                },
            )
            .await
    }
    fn context_projection(
        &self,
    ) -> Result<&dyn norte_code_plugin_api::context_projection::ContextProjectionPort, ExtensionError>
    {
        self.check(Some(PluginCapability::ReadContext))?;
        Ok(self)
    }

    async fn history(
        &self,
        cursor: Option<HistoryWindowCursor>,
        limit: u64,
    ) -> Result<HistoryWindowReply, ExtensionError> {
        self.charge()?;
        let cap = Some(PluginCapability::ReadHistory);
        self.check(cap)?;
        if !(1..=norte_code_wire::HISTORY_PAGE_MAX_ITEMS).contains(&limit) {
            return Err(ExtensionError::Invalid);
        }
        let page = self
            .service
            .transcript_window(
                &self.session,
                HistoryWindowRequest {
                    pagination: HistoryWindowVersion::ItemsV2,
                    include_rewound: false,
                    cursor,
                    limit,
                },
            )
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        self.check(cap)?;
        Ok(page)
    }

    async fn observe(&self, after: Option<u64>) -> Result<SessionObservation, ExtensionError> {
        self.charge()?;
        let cap = Some(PluginCapability::ObserveSession);
        self.check(cap)?;
        let observation = self
            .host
            .lifecycle_observation(&self.session, after)
            .await?;
        self.check(cap)?;
        Ok(observation)
    }

    async fn state(&self) -> Result<StateSnapshot, ExtensionError> {
        self.charge()?;
        let _guard = self.admit(Some(PluginCapability::ReadState))?;
        self.service.extension_state(&self.session, &self.owner)
    }

    async fn compare_exchange(
        &self,
        expected: u64,
        value: StateValue,
    ) -> Result<StateSnapshot, ExtensionError> {
        self.charge()?;
        self.check(Some(PluginCapability::WriteState))?;
        self.service
            .compare_extension_state(&self.session, &self.owner, expected, value, || {
                self.admit(Some(PluginCapability::WriteState))
            })
            .await
    }
}

impl NorteCodeRaepHost {
    pub(super) async fn run_scoped_action(
        &self,
        session: &str,
        id: &FrameId,
        controller: Option<(&str, uuid::Uuid)>,
        action: PreparedAction,
        command: String,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let (principal, proof) = controller.ok_or(HostError::Forbidden)?;
        let service = self.service_for_session(session)?;
        let ops = Operations {
            host: self,
            revision: service.configuration_revision(),
            remaining: 32.into(),
            service,
            session: SessionKey::new(session),
            owner: action.owner().clone(),
            generation: action.generation(),
            declared: action.capabilities().clone(),
            principal,
            proof,
        };
        ops.check(None).map_err(|_| HostError::Forbidden)?;
        let output = action.run_presented(&ops).await.map_err(|e| match e {
            ExtensionError::Denied | ExtensionError::Revoked => HostError::Forbidden,
            e => HostError::Service(ServiceFailure::caused_by(e)),
        })?;
        ops.check(None).map_err(|_| HostError::Forbidden)?;
        let result =
            norte_code_wire::ServerEventKind::PluginCommandCompleted(self.present_plugin_action(
                session,
                principal,
                proof,
                &ops.generation,
                &command,
                output,
            )?);
        let mut frame = Envelope::new(
            frame_type_for_event(&result),
            crate::payloads::canonical_event_payload(&result, |_| None),
            now_millis(),
        );
        session.clone_into(&mut frame.session_id);
        frame.reference = Some(id.clone());
        Ok(vec![frame])
    }
}
