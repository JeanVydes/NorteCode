//! Private embedding-host experiment. No extension receives this entry point or its inputs.
use super::{
    Arc, CallId, ChildWork, CompletionAuthority, CompletionDelivery, Digest, ExtensionError,
    PluginId, RunningChildJob, Service, SessionKey, Settlement, SubagentOutcome, SubagentRequest,
    WorkKey, WorkRecord, child_request, fingerprint,
};
use crate::service::subagents::SubagentRunner;
use norte_code_plugin_api::PluginCapability;

/// Definition owned by the embedding operator, not deserialized from a tool argument.
pub(in crate::service) struct FixedRecipe<'a> {
    pub(in crate::service) id: &'a str,
    pub(in crate::service) profile: &'a str,
    pub(in crate::service) provider: &'a str,
    pub(in crate::service) model: &'a str,
    pub(in crate::service) task: &'a str,
    pub(in crate::service) system: &'a str,
}
impl FixedRecipe<'_> {
    fn stamp(&self, work: &ChildWork) -> Result<Digest, ExtensionError> {
        let identity = (
            self.id,
            fingerprint(work),
            self.system,
            self.provider,
            self.model,
        );
        serde_json::to_vec(&identity)
            .map(|bytes| Digest::of(&bytes))
            .map_err(|_| ExtensionError::Invalid)
    }
}
pub(in crate::service) use norte_code_plugin_api::supervision::FixedReceipt as FixedResult;
mod lifetime;
pub(in crate::service) use lifetime::FixedCancellation;
use lifetime::Request;
mod configured;
mod route;
mod runner;
use runner::FixedRunner;
impl Service {
    /// A repeated key only reports previous admission; process-local authority is never rebuilt.
    pub(in crate::service) async fn queue_fixed_recipe(
        self: &Arc<Self>,
        parent: &SessionKey,
        owner: PluginId,
        key: WorkKey,
        recipe: &FixedRecipe<'_>,
        authorize: CompletionAuthority,
        lifetime: impl Into<FixedCancellation>,
    ) -> Result<FixedResult, ExtensionError> {
        let FixedCancellation { cancel, withdrawn } = lifetime.into();
        let work = ChildWork::new(
            key,
            recipe.profile.into(),
            recipe.task.into(),
            CompletionDelivery::Collect,
        )?;
        if recipe.system.trim().is_empty() || recipe.system.len() > 16 * 1024 {
            return Err(ExtensionError::Invalid);
        }
        let writer = self
            .sessions
            .writer(parent)
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        let original = authorize()?;
        let revision = self.configuration_revision();
        if !self.permits_extension_operation(
            parent,
            &owner,
            PluginCapability::SuperviseJobs,
            revision,
        ) || cancel.is_cancelled()
            || !self.interceptors.is_empty()
            || self.factory.as_ref().type_id() != std::any::TypeId::of::<crate::VendorModels>()
        {
            return Err(ExtensionError::Denied);
        }
        let (engine, _, _) = self
            .require_record(parent)
            .map_err(|_| ExtensionError::Unavailable)?;
        self.child_capacity_policy(engine, Some(work.profile()))
            .map_err(|_| ExtensionError::Denied)?;
        let mut row = self.supervision_row(parent)?;
        let claims = &mut row
            .stats
            .as_mut()
            .ok_or(ExtensionError::Unavailable)?
            .supervised_work;
        let stamp = recipe.stamp(&work)?;
        if let Some(prior) = claims.get(&owner, work.key().as_str()) {
            return if prior.fingerprint == stamp {
                Ok(match &prior.terminal {
                    Some((state, _)) => FixedResult::Settled(state.clone()),
                    None if prior.waiting_recipe => FixedResult::RecordedWaiting,
                    None => FixedResult::ClaimedUnsettled,
                })
            } else {
                Err(ExtensionError::Invalid)
            };
        }
        // An owned durable receipt is not a request to use today's model. Only a new claim needs the route.
        let operator_model = self.fixed_profile_model(parent, recipe)?;
        let call = CallId::new();
        if !claims.insert(
            owner.clone(),
            work.key().as_str().to_owned(),
            WorkRecord {
                call,
                fingerprint: stamp,
                waiting_recipe: true,
                terminal: None,
                output: None,
            },
        ) {
            return Err(ExtensionError::TooLarge);
        }
        let worker = self
            .jobs
            .admit_worker()
            .map_err(|_| ExtensionError::Unavailable)?;
        let service = self.clone();
        let request = Request {
            parent: parent.clone(),
            owner,
            work,
            system: recipe.system.into(),
            task: recipe.task.into(),
            model: operator_model,
            revision,
            call,
            authorize,
            cancel: cancel.clone(),
        };
        tokio::spawn(async move {
            let guards = (writer, original);
            service.publish_work_row(&request.parent, row).await?;
            tokio::spawn(async move {
                worker
                    .run(&cancel, service.fixed_worker(request, withdrawn))
                    .await;
            });
            drop(guards);
            Ok(FixedResult::Queued)
        })
        .await
        .map_err(|_| ExtensionError::Unavailable)?
    }
    async fn fixed_worker(
        self: Arc<Self>,
        r: Request,
        mut withdrawn: futures_util::future::BoxFuture<'static, ()>,
    ) {
        let mut changes = self.subagent_gate.changes();
        let end = || Settlement {
            service: self.clone(),
            parent: r.parent.clone(),
            owner: r.owner.clone(),
            key: r.work.key().clone(),
            call: r.call,
            notify: None,
        };
        loop {
            match self.try_fixed(&r).await {
                Ok(Some((job, runner, request))) => {
                    let control = self.delegation_ports.spawn.clone();
                    job.execute(runner, control, request, &r.cancel, Some(end()))
                        .await;
                    return;
                }
                Ok(None) => {
                    tokio::select! {_=changes.changed()=>{},()=r.cancel.cancelled()=>{},()=&mut withdrawn=>{r.cancel.cancel();}}
                }
                Err(_) => {
                    let empty = SubagentOutcome {
                        text: String::new(),
                        is_error: true,
                        child: None,
                        output_schema_valid: None,
                    };
                    drop(end().finish(true, &empty).await);
                    return;
                }
            }
        }
    }
    async fn try_fixed(
        self: &Arc<Self>,
        r: &Request,
    ) -> Result<Option<(RunningChildJob, Arc<FixedRunner>, SubagentRequest)>, ExtensionError> {
        let _writer = self
            .sessions
            .writer(&r.parent)
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        let _guard = (r.authorize)()?;
        if r.cancel.is_cancelled()
            || !self.permits_extension_operation(
                &r.parent,
                &r.owner,
                PluginCapability::SuperviseJobs,
                r.revision,
            )
        {
            return Err(ExtensionError::Denied);
        }
        if self.sessions.read(&r.parent, |s| {
            s.durable
                .supervised_work
                .get(&r.owner, r.work.key().as_str())
                .is_some_and(|c| c.waiting_recipe && c.call == r.call)
        }) != Some(true)
        {
            return Err(ExtensionError::Denied);
        }
        let (engine, _, _) = self
            .require_record(&r.parent)
            .map_err(|_| ExtensionError::Unavailable)?;
        let (scope, limit) = self
            .child_capacity_policy(engine, Some(r.work.profile()))
            .map_err(|_| ExtensionError::Denied)?;
        let settings = self
            .subagent_settings(&r.parent, Some(r.work.profile()))
            .map_err(|_| ExtensionError::Denied)?;
        if settings.system_prompt != r.system.as_ref() {
            return Err(ExtensionError::Denied);
        }
        let Ok(permit) = self.subagent_gate.acquire(&scope, limit) else {
            return Ok(None);
        };
        let mut row = self.supervision_row(&r.parent)?;
        if !row
            .stats
            .as_mut()
            .ok_or(ExtensionError::Unavailable)?
            .supervised_work
            .claim_waiting(&r.owner, r.work.key().as_str(), r.call)
        {
            return Err(ExtensionError::Invalid);
        }
        self.publish_work_row(&r.parent, row).await?;
        let id = self.register_fixed_job(r, engine)?;
        let service = Arc::downgrade(self);
        let owner = r.owner.clone();
        let p = r.parent.clone();
        let revision = r.revision;
        let cancel = r.cancel.clone();
        let check = r.authorize.clone();
        let call = r.call;
        let grant = crate::provider::NativeGrant::new(
            r.system.clone(),
            r.task.clone(),
            r.model.clone(),
            move || {
                let permission = check().ok()?;
                let s = service.upgrade()?;
                (!cancel.is_cancelled()
                    && s.jobs
                        .active_supervised_job(&p, call)
                        .is_some_and(|(session, _)| session == engine)
                    && s.permits_extension_operation(
                        &p,
                        &owner,
                        PluginCapability::SuperviseJobs,
                        revision,
                    ))
                .then_some(permission)
            },
        );
        let mut request = child_request(&r.work, engine, r.call);
        request.title = Some("Fixed operator work".into());
        let runner = Arc::new(FixedRunner {
            service: self.clone(),
            grant,
        });
        Ok(Some((
            RunningChildJob::new(self.jobs.clone(), id, permit),
            runner,
            request,
        )))
    }

    fn register_fixed_job(
        &self,
        r: &Request,
        engine: norte::SessionId,
    ) -> Result<String, ExtensionError> {
        self.jobs
            .try_start_supervised(
                &r.parent,
                engine,
                r.call,
                "fixed operator recipe",
                r.cancel.clone(),
            )
            .map_err(|_| ExtensionError::Unavailable)
    }
}
