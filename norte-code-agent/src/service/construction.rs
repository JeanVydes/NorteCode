//! Building a service and the engines it runs turns with.

mod closed_media;
mod interceptors;
mod submitted_text;
pub(super) use submitted_text::SubmittedText;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use norte::{BlobStore, Layer, LayerStack, Model};
use norte_code_config::Config;
use norte_code_core::catalog::Catalog;
use norte_code_core::directory::DirectoryBackend;
use norte_code_store_memory::{InMemoryDirectory, InMemoryStore};
use norte_code_wire::{CompactionWhen, SessionKey};
use tokio::sync::Mutex as AsyncMutex;

use crate::provider::{ModelFactory, ModelSpec};
use crate::runtime::{
    Harness, HarnessBuilder, HarnessConfig, InMemoryBlobStore, Store, TurnInterceptor,
};
use crate::telemetry::{Telemetry, TelemetryLayer, TelemetryObserver};
use crate::{DEFAULT_SUBAGENT_SYSTEM_PROMPT, ServiceError};

use super::approvals::{ApprovalRules, SessionPolicy};
use super::compaction_mechanism::{CompactionGate, CompactionLayer};
use super::confined_files::ConfinedFileSystem;
use super::delegator;
use super::detach::DetachRegistry;
use super::effects::EffectJournal;
use super::jobs::JobRegistry;
use super::plugin_messages::PluginMessages;
use super::prompt::{compose_system_prompt, load_project_instructions};
use super::skills::discover_skills;
use super::steering::Steering;
use super::tooling::{EditSource, ToolActivity};
use super::{Service, ServiceProfiles};

#[cfg(test)]
#[allow(clippy::unnecessary_wraps)]
fn default_title_model() -> Option<Arc<dyn Model>> {
    let reference = norte::ModelRef::new(
        norte::ProviderId::new("test").expect("provider"),
        norte::ModelId::new("title").expect("model"),
    );
    Some(
        Arc::new(norte_testing::ScriptedModel::new(reference).turn_text("Generated title"))
            as Arc<dyn Model>,
    )
}

#[cfg(not(test))]
fn default_title_model() -> Option<Arc<dyn Model>> {
    None
}

impl Service {
    /// Builds a service with an in-memory session directory.
    ///
    /// The default spec is used for new sessions; every turn builds an engine
    /// for the session's current spec over the shared store and blob store.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when the default model cannot be built.
    pub fn new(
        config: Config,
        catalog: Arc<Catalog>,
        default_spec: Option<ModelSpec>,
        factory: Arc<dyn ModelFactory>,
        store: Arc<dyn Store>,
        blobs: Arc<dyn BlobStore>,
        system_prompt: impl Into<String>,
    ) -> Result<Self, ServiceError> {
        Self::build(
            config,
            catalog,
            default_spec,
            factory,
            store,
            blobs,
            Arc::new(InMemoryDirectory::new()),
            system_prompt,
            None,
        )
    }

    /// Builds a service that restores its sessions from `directory`.
    ///
    /// Restored models are resolved using their recorded profile, not the default credentials.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when the default model cannot be built or the
    /// directory cannot be read.
    #[allow(clippy::too_many_arguments)]
    pub async fn with_directory(
        config: impl Into<ServiceProfiles>,
        catalog: Arc<Catalog>,
        default_spec: Option<ModelSpec>,
        factory: Arc<dyn ModelFactory>,
        store: Arc<dyn Store>,
        blobs: Arc<dyn BlobStore>,
        directory: Arc<dyn DirectoryBackend>,
        system_prompt: impl Into<String>,
    ) -> Result<Self, ServiceError> {
        Self::restore_directory(
            config.into(),
            catalog,
            default_spec,
            factory,
            store,
            blobs,
            directory,
            system_prompt.into(),
            None,
        )
        .await
    }

    /// Restore only sessions bound to the daemon's captured canonical workspace.
    /// Records from other or unknown workspaces are reserved but not loaded
    /// or repaired. This does not change ownership in the shared directory.
    ///
    /// # Errors
    /// Fails if the current workspace cannot be resolved without ambiguity or
    /// if service construction or directory restoration fails. The caller
    /// must capture the canonical path at its trusted composition boundary,
    /// before loading any workspace-specific configuration or extensions.
    #[allow(clippy::too_many_arguments)]
    pub async fn with_workspace_directory(
        config: impl Into<ServiceProfiles>,
        catalog: Arc<Catalog>,
        default_spec: Option<ModelSpec>,
        factory: Arc<dyn ModelFactory>,
        store: Arc<dyn Store>,
        blobs: Arc<dyn BlobStore>,
        directory: Arc<dyn DirectoryBackend>,
        system_prompt: impl Into<String>,
        workspace: PathBuf,
    ) -> Result<Self, ServiceError> {
        if !workspace.is_absolute()
            || std::fs::canonicalize(&workspace).ok().as_ref() != Some(&workspace)
        {
            return Err(ServiceError::History(
                "daemon workspace is not canonical".into(),
            ));
        }
        if workspace
            .to_str()
            .is_none_or(|path| path.contains(char::REPLACEMENT_CHARACTER))
        {
            return Err(ServiceError::History(
                "daemon workspace is not unambiguous UTF-8".into(),
            ));
        }
        Self::restore_directory(
            config.into(),
            catalog,
            default_spec,
            factory,
            store,
            blobs,
            directory,
            system_prompt.into(),
            Some(workspace),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn restore_directory(
        profiles: ServiceProfiles,
        catalog: Arc<Catalog>,
        default_spec: Option<ModelSpec>,
        factory: Arc<dyn ModelFactory>,
        store: Arc<dyn Store>,
        blobs: Arc<dyn BlobStore>,
        directory: Arc<dyn DirectoryBackend>,
        system_prompt: String,
        workspace: Option<PathBuf>,
    ) -> Result<Self, ServiceError> {
        let scoped = workspace.is_some();
        let service = Self::build(
            profiles.default,
            catalog,
            default_spec,
            factory,
            store,
            blobs,
            directory,
            system_prompt,
            workspace,
        )?;
        service.configuration.edit(|candidate| {
            candidate.set_tool_policy(profiles.policy);
            Ok(())
        })?;
        let mut configured = profiles.others;
        let default = service.config();
        configured.insert(default.id.clone(), default);
        service.install_profiles(configured);
        service.reload_mcp().await;
        // Verify each binding before startup repair; a quarantined row must
        // retain even its pre-crash phase until the matching binding is restored.
        let bound = if scoped {
            Some(service.workspace_root.to_str().ok_or_else(|| {
                ServiceError::History("daemon workspace is not unambiguous UTF-8".into())
            })?)
        } else {
            None
        };
        service.load_sessions(bound).await?;
        service.effects.load().await?;
        Ok(service)
    }

    /// Starts a session without a message.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when the engine cannot create the session or the
    /// directory cannot record it.
    pub async fn start_session(&self, title: Option<String>) -> Result<SessionKey, ServiceError> {
        self.create_session(title).await
    }

    /// The sessions the client can see, newest first.
    #[must_use]
    pub fn sessions(&self) -> Vec<norte_code_wire::SessionInfo> {
        self.list_sessions()
    }

    /// Registers an interceptor the engine consults during every turn.
    ///
    /// The engine asks the interceptors at the safe points of a turn: before
    /// the turn's input, before every model request and before the turn ends.
    /// An interceptor may let the turn go on, add messages to the history, or
    /// stop the turn with a reason. A stopped turn is reported to the client
    /// as [`norte_code_wire::ServerEventKind::TurnStopped`], which reads as a decision and not
    /// as a failure.
    ///
    /// The steering interceptor the service owns is always registered; the
    /// host's own interceptors are consulted after it.
    #[must_use]
    pub fn with_interceptor(mut self, interceptor: Arc<dyn TurnInterceptor>) -> Self {
        self.interceptors.push(interceptor);
        self
    }

    /// Uses `model` for internal title requests instead of the session's model.
    #[must_use]
    pub fn with_title_model(mut self, model: Arc<dyn Model>) -> Self {
        self.title_model = Some(model);
        self
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn build(
        config: Config,
        catalog: Arc<Catalog>,
        default_spec: Option<ModelSpec>,
        factory: Arc<dyn ModelFactory>,
        store: Arc<dyn Store>,
        blobs: Arc<dyn BlobStore>,
        directory: Arc<dyn DirectoryBackend>,
        system_prompt: impl Into<String>,
        workspace: Option<PathBuf>,
    ) -> Result<Self, ServiceError> {
        let workspace_root = workspace.unwrap_or_else(|| {
            let current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            std::fs::canonicalize(&current).unwrap_or(current)
        });
        let project = load_project_instructions(&workspace_root);
        let project_path = project.as_ref().map(|project| project.path.clone());
        let project_chars = project
            .as_ref()
            .map_or(0, |project| project.text.chars().count());
        let skills = Arc::new(discover_skills(&config, &workspace_root));
        let skill_index: Vec<String> = skills
            .skills_by_precedence()
            .iter()
            .map(|skill| skill.name.clone())
            .collect();
        let default_system_prompt = system_prompt.into();
        // This fallback is the host default, not the initially configured
        // profile's override: removing that override later must not resurrect it.
        let system_prompt =
            compose_system_prompt(&default_system_prompt, project.as_ref(), &skill_index);
        let subagent_base = DEFAULT_SUBAGENT_SYSTEM_PROMPT;
        let subagent_system_prompt =
            compose_system_prompt(subagent_base, project.as_ref(), &skill_index);
        let effects = Arc::new(EffectJournal::new(directory.clone()));
        let activity = Arc::new(ToolActivity::default());
        let (delegation_sender, delegation_receiver) = super::delegation::channel::channel();
        let subagent_gate = Arc::default();
        let configuration = Arc::new(super::configuration::ConfigAuthority::new(
            super::configuration::RuntimeConfiguration::initial(
                config,
                catalog,
                default_spec,
                skills,
            ),
        ));
        let approval_rules = Arc::new(ApprovalRules::from_authority(configuration.clone()));
        let service = Self {
            max_queued_inputs: AtomicUsize::new(8),
            session_archiver_started: AtomicBool::new(false),
            configuration,
            profile_edit: AsyncMutex::new(()),
            plugin_messages: Arc::new(PluginMessages::default()),
            store,
            blobs,
            factory,
            title_model: default_title_model(),
            system_prompt,
            subagent_system_prompt,
            project_path,
            project_chars,
            workspace_root,
            children: Arc::new(delegator::ChildRegistry::new()),
            subagent_gate,
            observed_secrets: RwLock::new(Vec::new()),
            ledger: directory.clone(),
            directory,
            effects,
            activity,
            sessions: super::session_index::SessionRegistry::default(),
            steering: Arc::new(Steering::default()),
            jobs: Arc::new(JobRegistry::default()),
            detaches: Arc::new(DetachRegistry::default()),
            interceptors: Vec::new(),
            // Connected in `with_directory`, which can await; `new` cannot.
            mcp_servers: RwLock::new(BTreeMap::new()),
            mcp_refresh: AsyncMutex::new(()),
            delegation_events: delegation_sender,
            delegation_rx: Mutex::new(Some(delegation_receiver)),
            delegation_ports: super::delegation::ports::Ports::default(),
            turns: super::turn_coordinator::TurnCoordinator::default(),
            auto_turns: super::auto_turns::AutoTurns::default(),
            job_turn_policies: Mutex::new(HashMap::new()),
            session_tree_lock: AsyncMutex::new(()),
            auto_request_id: AtomicU64::new(1 << 62),
            approval_rules,
            plugin_configuration: std::sync::OnceLock::new(),
            config_path: Mutex::new(norte_code_config::user_config_path()),
            telemetry: Arc::new(Telemetry::default()),
        };
        // Fail at construction, not at the first message, when the model's
        // provider cannot be built. A run with no configured model carries an
        // empty spec and is validated later, when one is chosen.
        let spec = service.default_spec();
        if let Some(spec) = spec
            && !spec.model.trim().is_empty()
        {
            let _ = service.engine(&spec, None)?;
        }
        Ok(service)
    }

    /// Builds a service over an in-memory store.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when the model cannot be built.
    pub fn in_memory(
        config: Config,
        catalog: Arc<Catalog>,
        spec: &ModelSpec,
        factory: Arc<dyn ModelFactory>,
        system_prompt: impl Into<String>,
    ) -> Result<Self, ServiceError> {
        Self::new(
            config,
            catalog,
            Some(spec.clone()),
            factory,
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            system_prompt,
        )
    }

    /// Tool declarations follow the session snapshot: changing the withheld
    /// list underneath a live conversation would invalidate its cached prefix.
    pub(super) fn engine(
        &self,
        spec: &ModelSpec,
        key: Option<&SessionKey>,
    ) -> Result<Harness, ServiceError> {
        self.engine_with_layers(spec, key, None, None)
    }

    /// Builds an engine whose requests pass through the telemetry layer, plus
    /// an optional eager-compaction layer.
    pub(super) fn engine_with_layers(
        &self,
        spec: &ModelSpec,
        key: Option<&SessionKey>,
        compaction: Option<Arc<CompactionGate>>,
        submitted: Option<SubmittedText>,
    ) -> Result<Harness, ServiceError> {
        self.engine_with_model(spec, key, compaction, submitted, None)
    }

    pub(super) fn engine_with_model(
        &self,
        spec: &ModelSpec,
        key: Option<&SessionKey>,
        compaction: Option<Arc<CompactionGate>>,
        submitted: Option<SubmittedText>,
        model: Option<Arc<dyn Model>>,
    ) -> Result<Harness, ServiceError> {
        let configuration = self.configuration.active();
        let registered_revision = configuration.revision();
        let profile = match key {
            Some(key) => self.profile_for_session_in(key, &configuration)?,
            None => configuration.default_profile().clone(),
        };
        let (fixed, model, media) =
            self.execution_ports(key, &profile, spec, model, compaction.is_some(), submitted)?;
        let (tools, identities) =
            self.registered_tools_in(&self.tool_selection_for(key), key, &profile, &configuration)?;
        closed_media::check_tools(fixed, tools.is_empty())?;
        let limit = profile.max_iterations.unwrap_or(usize::MAX);
        let mut builder = HarnessBuilder::new()
            .store(Arc::clone(&self.store))
            .blobs(Arc::clone(&self.blobs))
            .media_adapter(media)
            .model(model)
            .tools(tools)
            .authorization(Arc::new(
                SessionPolicy::new(
                    Arc::clone(&self.approval_rules),
                    Arc::clone(&self.activity),
                    identities,
                    profile.id.clone(),
                    registered_revision,
                    self.session_approval_overlay(key)?,
                )
                .with_tool_gates(self.plugin_configuration.get().map_or_else(
                    Vec::new,
                    |host| {
                        host.tool_gates(
                            norte_code_plugin_api::tool_gate::GateSurface::Tools,
                            &profile.plugins,
                        )
                    },
                )),
            ))
            .config(HarnessConfig {
                max_iterations: submitted.map_or(limit, |_| limit.min(1)),
                ..HarnessConfig::default()
            })
            .tool_metadata({
                let activity = Arc::clone(&self.activity);
                let files: Arc<dyn norte_tools::files::FileSystem> =
                    Arc::new(ConfinedFileSystem::local(
                        self.workspace_root.clone(),
                        profile.tools.confinement.workspace_only,
                    ));
                move |info| {
                    let activity = Arc::clone(&activity);
                    let files = Arc::clone(&files);
                    let info = info.clone();
                    Box::pin(async move {
                        if info.tool.as_str() == "edit"
                            && let Some(source) = EditSource::from_arguments(&info.arguments)
                            && let Some(text) = source.read(&*files).await
                        {
                            activity.snapshot(info.call_id, text);
                        }
                        activity
                            .arguments
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(info.call_id, info.arguments.clone());
                        BTreeMap::new()
                    })
                }
            })
            .observers(vec![
                Arc::new(TelemetryObserver::new(Arc::clone(&self.telemetry)))
                    as Arc<dyn crate::runtime::Observer>,
            ])
            .interceptors(self.turn_interceptors(&profile, spec));
        let mut layers: Vec<Arc<dyn Layer>> = Vec::new();
        if let Some(gate) = compaction.filter(|_| self.legacy_automatic_context_available()) {
            layers.push(Arc::new(CompactionLayer { gate }));
        }
        if key.is_some()
            && let Some(host) = self.plugin_configuration.get()
        {
            let config = Arc::clone(&self.configuration);
            layers.extend(host.inference_layers(
                &profile.plugins,
                Arc::new(move || config.active().revision() == registered_revision),
            ));
        }
        layers.push(Arc::new(TelemetryLayer::new(
            Arc::clone(&self.telemetry),
            spec.clone(),
            profile.tools.confinement.sandbox.enabled,
            profile.tools.confinement.sandbox.network,
        )));
        if let Some(layer) = submitted {
            layers.push(Arc::new(layer));
        }
        builder = builder.layers(LayerStack::new(layers));
        Ok(builder.build()?)
    }

    /// The eager-compaction gate, when enabled and the model declares a context
    /// window. Without a window there is no threshold to compare against.
    pub(super) fn compaction_gate(
        &self,
        spec: &ModelSpec,
        profile: &Config,
    ) -> Option<Arc<CompactionGate>> {
        if !profile.compaction.enabled
            || profile.compaction.trigger != CompactionWhen::Eager
            || !self.legacy_automatic_context_available()
        {
            return None;
        }
        let max_context = spec.capabilities.max_context()?;
        Some(Arc::new(CompactionGate::new(
            max_context,
            profile.compaction.threshold,
            profile.compaction.keep_recent,
        )))
    }
}
