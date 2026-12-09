//! Catalogue projection and reasoning resolution for a selected model.
//!
//! It also owns the switch between models: a switch that arrives while the
//! session is busy is kept until the next turn boundary, where it is applied
//! or dropped.

use std::sync::Arc;

use norte::{Reasoning as ReasoningCapability, ReasoningRequest, ToolKind};
use norte_code_core::catalog::{Catalog, load_catalog_files, load_catalog_raw, save_catalog_files};
use norte_code_wire::catalog::{Model, Provider};
use norte_code_wire::{
    ModelInfo, Reasoning as ProtocolReasoning, ReasoningInfo, ServerEvent, ServerEventKind,
    SessionKey,
};

use crate::ServiceError;
use crate::provider::ModelSpec;
use crate::runtime::reasoning::effort_name;

use super::mapping::single;
use super::{EventStream, Service};

/// Flattens a catalogue for a picker.
///
/// The capabilities come from the provider's preferred wire: the one a session
/// opens on when nobody named another: because the list is what a person picks
/// from and the entry has to describe what picking it will get.
#[must_use]
pub fn model_list(catalog: &Catalog) -> Vec<ModelInfo> {
    let mut models = Vec::new();
    for entry in catalog.models() {
        let Some(wire) = entry.provider.preferred_wire() else {
            // A provider with no wire cannot serve anything, and offering its
            // models would be offering a choice that fails when taken.
            continue;
        };
        let capabilities = norte_code_core::catalog::capabilities(entry.model, wire.schema);
        let mut efforts: Vec<String> = capabilities
            .reasoning
            .efforts
            .iter()
            .map(|effort| effort_name(*effort).to_owned())
            .collect();
        efforts.sort();
        models.push(ModelInfo {
            provider: entry.model.provider_id.clone(),
            model: entry.model.id.clone(),
            name: entry.model.name.clone(),
            description: entry.model.description.clone(),
            max_context: capabilities.max_context,
            max_output: capabilities.max_output,
            tools: capabilities.tool_kinds.contains(&ToolKind::Function),
            input: entry.model.modalities.input.clone(),
            output: entry.model.modalities.output.clone(),
            reasoning: ReasoningInfo {
                supported: capabilities.reasoning.supported,
                can_disable: capabilities.reasoning.can_disable,
                efforts,
                supports_budget: capabilities.reasoning.supports_budget,
                max_budget: capabilities.reasoning.max_budget,
            },
            deprecated: entry.model.status
                == Some(norte_code_wire::catalog::ModelStatus::Deprecated),
        });
    }
    models
}

/// Resolves the effective reasoning setting without turning it into a Norte
/// request.
///
/// An explicit setting wins over the configured default. Every setting is
/// checked before the turn starts: an unsupported effort or budget is a typed
/// error, never a silent downgrade. This is also what debug output shows: an
/// implicit `auto` becomes medium (or the closest lower declared effort) when
/// the model supports reasoning.
///
/// The decision itself is [`crate::runtime::reasoning`]: this is the service's
/// name for it, kept so a caller of the service does not import the runtime.
///
/// # Errors
///
/// Returns [`ServiceError::Reasoning`] when the setting is malformed, the
/// model does not support it, or a budget exceeds the model's cap.
pub fn effective_reasoning(
    requested: Option<&ProtocolReasoning>,
    configured: &serde_json::Value,
    capabilities: &ReasoningCapability,
) -> Result<ProtocolReasoning, ServiceError> {
    crate::runtime::reasoning::effective_reasoning(requested, configured, capabilities)
}

/// Resolves the effective setting and maps it to the engine's request type.
pub(super) fn resolve_reasoning(
    requested: Option<&ProtocolReasoning>,
    configured: &serde_json::Value,
    capabilities: &ReasoningCapability,
) -> Result<ReasoningRequest, ServiceError> {
    crate::runtime::reasoning::resolve_reasoning(requested, configured, capabilities)
}

impl Service {
    /// The models the picker shows, as an event.
    pub(super) fn list_models_event(&self, request_id: u64) -> EventStream {
        single(
            request_id,
            None,
            ServerEventKind::ModelList(norte_code_wire::ModelList {
                models: self.list_models(),
            }),
        )
    }

    /// The catalogue with its origin, for the editor.
    pub(super) fn catalog_detail_event(&self, request_id: u64) -> EventStream {
        let catalog = self.catalog();
        let config = self.config();
        let (plugin_providers, plugin_models) = self.lock_plugin_catalogue().clone();
        let file_providers: std::collections::BTreeSet<String> = load_catalog_raw()
            .map(|(providers, _)| providers.providers.into_keys().collect())
            .unwrap_or_default();
        let file_models: std::collections::BTreeSet<(String, String)> = load_catalog_raw()
            .map(|(_, models)| {
                models
                    .models
                    .into_iter()
                    .map(|model| (model.provider_id, model.id))
                    .collect()
            })
            .unwrap_or_default();
        let _ = (&plugin_providers, &plugin_models);

        let providers = catalog
            .provider_entries()
            .iter()
            .map(
                |(provider_id, provider)| norte_code_wire::CatalogProviderInfo {
                    provider_id: provider_id.clone(),
                    name: if provider.name.is_empty() {
                        provider_id.clone()
                    } else {
                        provider.name.clone()
                    },
                    api: provider.wires.first().map(|wire| wire.api.clone()),
                    from_file: file_providers.contains(provider_id),
                    model_count: catalog
                        .model_entries()
                        .iter()
                        .filter(|model| &model.provider_id == provider_id)
                        .count(),
                    environment_keys: provider.environment_keys.clone(),
                    key_source: config.key_source(provider_id, &provider.environment_keys),
                },
            )
            .collect();
        let models = catalog
            .model_entries()
            .iter()
            .map(|model| norte_code_wire::CatalogModelInfo {
                provider: model.provider_id.clone(),
                model: model.id.clone(),
                name: model.name.clone(),
                from_file: file_models.contains(&(model.provider_id.clone(), model.id.clone())),
            })
            .collect();
        single(
            request_id,
            None,
            ServerEventKind::CatalogDetail(norte_code_wire::CatalogDetail { providers, models }),
        )
    }

    /// Flattens the catalogue for a picker, applying the config overrides.
    pub(super) fn list_models(&self) -> Vec<ModelInfo> {
        model_list(&self.catalog())
    }

    /// Adds or replaces a provider in `providers.json`.
    ///
    /// A provider that a plugin injected is not in the file, so it is refused:
    /// writing it here would either duplicate it or be overwritten on the next
    /// start, and neither is what the person meant.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::Catalog`] when the entry is not a well-formed
    /// provider or the file cannot be written.
    pub(super) fn upsert_provider(
        &self,
        request_id: u64,
        provider_id: &str,
        provider: Provider,
    ) -> Result<EventStream, ServiceError> {
        if provider_id.trim().is_empty() {
            return Err(ServiceError::History("a provider needs an id".to_owned()));
        }
        if provider.wires.is_empty() {
            return Err(ServiceError::History(format!(
                "provider `{provider_id}` needs at least one wire"
            )));
        }
        let (mut providers, models) = load_catalog_raw().map_err(ServiceError::Catalog)?;
        providers.providers.insert(provider_id.to_owned(), provider);
        save_catalog_files(&providers, &models).map_err(ServiceError::Catalog)?;
        self.reload_catalog(request_id)
    }

    /// Removes a provider and every model that names it.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::Catalog`] when the provider is not in the file or
    /// the file cannot be written.
    pub(super) fn remove_provider(
        &self,
        request_id: u64,
        provider_id: &str,
    ) -> Result<EventStream, ServiceError> {
        let (mut providers, mut models) = load_catalog_raw().map_err(ServiceError::Catalog)?;
        if providers.providers.remove(provider_id).is_none() {
            return Err(ServiceError::History(format!(
                "`{provider_id}` is not in providers.json; a plugin's providers are the \
                 plugin's to remove"
            )));
        }
        models
            .models
            .retain(|model| model.provider_id != provider_id);
        save_catalog_files(&providers, &models).map_err(ServiceError::Catalog)?;
        self.reload_catalog(request_id)
    }

    /// Adds or replaces a model in `models.json`, keyed by provider and id.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::Catalog`] when the entry is malformed or names a
    /// provider the file does not have.
    pub(super) fn upsert_model(
        &self,
        request_id: u64,
        model: Model,
    ) -> Result<EventStream, ServiceError> {
        if model.id.trim().is_empty() {
            return Err(ServiceError::History("a model needs an id".to_owned()));
        }
        let (providers, mut models) = load_catalog_raw().map_err(ServiceError::Catalog)?;
        if !providers.providers.contains_key(&model.provider_id) {
            return Err(ServiceError::History(format!(
                "`{}` is not in providers.json",
                model.provider_id
            )));
        }
        models.models.retain(|existing| {
            !(existing.provider_id == model.provider_id && existing.id == model.id)
        });
        models.models.push(model);
        save_catalog_files(&providers, &models).map_err(ServiceError::Catalog)?;
        self.reload_catalog(request_id)
    }

    /// Removes one model from `models.json`.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::Catalog`] when the model is not in the file.
    pub(super) fn remove_model(
        &self,
        request_id: u64,
        provider_id: &str,
        model_id: &str,
    ) -> Result<EventStream, ServiceError> {
        let (providers, mut models) = load_catalog_raw().map_err(ServiceError::Catalog)?;
        let before = models.models.len();
        models
            .models
            .retain(|model| !(model.provider_id == provider_id && model.id == model_id));
        if models.models.len() == before {
            return Err(ServiceError::History(format!(
                "`{provider_id}/{model_id}` is not in models.json"
            )));
        }
        save_catalog_files(&providers, &models).map_err(ServiceError::Catalog)?;
        self.reload_catalog(request_id)
    }

    /// Re-reads the two catalogue files.
    ///
    /// A person who added a model to `models.json` should not have to restart
    /// the process to see it. Nothing is fetched: the files are the only place
    /// a model comes from, and a plugin writes them.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::Catalog`] when a file is missing or malformed.
    /// The catalogue already in memory is left alone in that case: a file being
    /// edited is not a reason to lose the models the session can already use.
    pub(super) fn reload_catalog(&self, request_id: u64) -> Result<EventStream, ServiceError> {
        // The files are the source, and the plugin catalogue is folded over
        // them: a plugin's providers and models are as real as a person's
        // and must survive a reload instead of dropping out of the picker.
        let mut catalog = match load_catalog_files() {
            Ok(catalog) => catalog,
            Err(error) => {
                let (providers, models) = self.lock_plugin_catalogue().clone();
                if providers.providers.is_empty() && models.models.is_empty() {
                    return Err(error.into());
                }
                Catalog::default()
            }
        };
        let (providers, models) = self.lock_plugin_catalogue().clone();
        for skipped in catalog.extend(providers.providers, models.models) {
            tracing::warn!("skipping plugin catalogue entry during reload: {skipped}");
        }
        for warning in catalog.warnings() {
            tracing::warn!("catalogue entry was adjusted: {warning}");
        }
        let models = catalog.model_count();
        *self.lock_catalog_write() = Arc::new(catalog);
        Ok(single(
            request_id,
            None,
            ServerEventKind::CatalogUpdated(norte_code_wire::CatalogUpdated { models }),
        ))
    }

    /// Switches the session's model, or queues the switch for the next turn
    /// boundary when a live turn owns it.
    pub(super) async fn set_model_event(
        &self,
        request_id: u64,
        session: SessionKey,
        provider: String,
        model: String,
    ) -> Result<EventStream, ServiceError> {
        let spec = self.resolve_model_switch(&session, &provider, &model)?;
        match self.set_model(&session, spec).await {
            Ok(()) => Ok(single(
                request_id,
                Some(session),
                ServerEventKind::ModelChanged(norte_code_wire::ModelChanged { provider, model }),
            )),
            // A live turn owns the boundary. Accept the request now and keep it
            // durable; `start_turn` applies it when the session is idle.
            Err(ServiceError::Unsupported(_)) => {
                {
                    let mut sessions = self.lock_sessions();
                    let record = sessions
                        .get_mut(&session)
                        .ok_or_else(|| ServiceError::UnknownSession(session.to_string()))?;
                    record.durable.pending_model =
                        Some(norte_code_core::pending_model::PendingModel {
                            provider: provider.clone(),
                            model: model.clone(),
                        });
                }
                self.persist(&session).await?;
                Ok(single(
                    request_id,
                    Some(session),
                    ServerEventKind::ModelQueued(norte_code_wire::ModelQueued { provider, model }),
                ))
            }
            Err(error) => Err(error),
        }
    }

    /// Resolves a provider and a model and checks them against the stored
    /// reasoning before the switch is queued or applied.
    pub(super) fn resolve_model_switch(
        &self,
        session: &SessionKey,
        provider: &str,
        model: &str,
    ) -> Result<ModelSpec, ServiceError> {
        // The catalogue first, a configured provider second, which is how a run
        // resolves the same pair. Going straight to the catalogue failed on
        // every provider the catalogue does not list: `exa`, `river`, any
        // private endpoint declared in the config and nowhere else: so
        // `/model exa/…` said the provider was unknown while `--provider exa`
        // worked.
        let spec = self.default_spec_for(&self.lock_config(), &self.catalog(), provider, model)?;
        self.ensure_model_supports_reasoning(session, &spec)?;
        Ok(spec)
    }

    /// Blocks a switch that would make a stored reasoning setting unsupported.
    pub(super) fn ensure_model_supports_reasoning(
        &self,
        key: &SessionKey,
        spec: &ModelSpec,
    ) -> Result<(), ServiceError> {
        let (session_reasoning, pending_reasoning) = {
            let sessions = self.lock_sessions();
            let record = sessions
                .get(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            (
                record.durable.reasoning.clone(),
                record.durable.pending_reasoning.clone(),
            )
        };
        for setting in [session_reasoning.as_ref(), pending_reasoning.as_ref()]
            .into_iter()
            .flatten()
        {
            resolve_reasoning(
                Some(setting),
                &self.config().reasoning.default,
                &spec.capabilities.reasoning,
            )?;
        }
        Ok(())
    }

    pub(super) async fn set_model(
        &self,
        key: &SessionKey,
        spec: ModelSpec,
    ) -> Result<(), ServiceError> {
        let (nid, _, phase) = self.require_record(key)?;
        if phase != norte_code_wire::Phase::Idle {
            return Err(ServiceError::Unsupported(
                "switch the model at a turn boundary",
            ));
        }
        let engine = self.engine(&spec, Some(key))?;
        if engine.session(nid).await?.phase != crate::runtime::Phase::Idle {
            return Err(ServiceError::Unsupported(
                "switch the model at a turn boundary",
            ));
        }
        {
            let mut lock = self.lock_sessions();
            let record = lock
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            record.durable.spec = Some(spec);
            record.durable.pending_model = None;
        }
        self.persist(key).await
    }

    /// Applies a queued model switch when the session reaches an idle turn
    /// boundary. An approval or question continuation is not a boundary, so it
    /// leaves the request queued for the next real turn.
    pub(super) async fn apply_pending_model(
        &self,
        request_id: u64,
        key: &SessionKey,
    ) -> Result<Option<ServerEvent>, ServiceError> {
        let Some(norte_code_core::pending_model::PendingModel { provider, model }) = self
            .lock_sessions()
            .get(key)
            .and_then(|record| record.durable.pending_model.clone())
        else {
            return Ok(None);
        };
        let spec = match self.resolve_model_switch(key, &provider, &model) {
            Ok(spec) => spec,
            Err(error) => {
                // The queued switch cannot be honoured anymore: the model left
                // the catalogue, or the session's settings refuse it. The turn
                // goes on with the current model; failing here would break
                // every turn of the session from now on.
                tracing::warn!(
                    session = %key,
                    provider = %provider,
                    model = %model,
                    %error,
                    "dropping a queued model switch that cannot be honoured"
                );
                self.clear_pending_model(key).await;
                return Ok(None);
            }
        };
        match self.set_model(key, spec).await {
            Ok(()) => Ok(Some(ServerEvent::new(
                request_id,
                Some(key.clone()),
                ServerEventKind::ModelChanged(norte_code_wire::ModelChanged { provider, model }),
            ))),
            Err(ServiceError::Unsupported(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Forgets a queued model switch.
    pub(super) async fn clear_pending_model(&self, key: &SessionKey) {
        {
            let mut sessions = self.lock_sessions();
            let Some(record) = sessions.get_mut(key) else {
                return;
            };
            record.durable.pending_model = None;
        }
        if let Err(error) = self.persist(key).await {
            tracing::warn!(session = %key, %error, "could not store the dropped model switch");
        }
    }
}
