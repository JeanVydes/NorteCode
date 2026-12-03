//! Catalogue projection and reasoning resolution for a selected model.
//!
//! It also owns the switch between models: a switch that arrives while the
//! session is busy is kept until the next turn boundary, where it is applied
//! or dropped.

use std::sync::Arc;

use norte::{Reasoning as ReasoningCapability, ReasoningEffort, ReasoningRequest, ToolKind};
use norte_code_protocol::catalog::{
    Catalog, load_catalog_files, load_catalog_raw, save_catalog_files,
};
use norte_code_wire::catalog::{Model, Provider};
use norte_code_wire::{
    Modality, ModelInfo, Reasoning as ProtocolReasoning, ReasoningInfo, ServerEvent,
    ServerEventKind, SessionKey,
};

use crate::ServiceError;
use crate::provider::ModelSpec;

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
        let capabilities = norte_code_protocol::catalog::capabilities(entry.model, wire.schema);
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
            input: entry
                .model
                .modalities
                .input
                .iter()
                .copied()
                .map(modality_of)
                .collect(),
            output: entry
                .model
                .modalities
                .output
                .iter()
                .copied()
                .map(modality_of)
                .collect(),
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

/// The wire's name for a catalogue modality.
fn modality_of(modality: norte_code_wire::catalog::Modality) -> Modality {
    match modality {
        norte_code_wire::catalog::Modality::Text => Modality::Text,
        norte_code_wire::catalog::Modality::Image => Modality::Image,
        norte_code_wire::catalog::Modality::Audio => Modality::Audio,
        norte_code_wire::catalog::Modality::Video => Modality::Video,
        norte_code_wire::catalog::Modality::File => Modality::File,
    }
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
/// # Errors
///
/// Returns [`ServiceError::Reasoning`] when the setting is malformed, the
/// model does not support it, or a budget exceeds the model's cap.
pub fn effective_reasoning(
    requested: Option<&ProtocolReasoning>,
    configured: &serde_json::Value,
    capabilities: &ReasoningCapability,
) -> Result<ProtocolReasoning, ServiceError> {
    let setting = if let Some(setting) = requested {
        setting.clone()
    } else {
        let configured = parse_configured_reasoning(configured)?;
        // The implicit default is medium: it leaves room for a useful answer
        // without asking every model for its most expensive effort. When a
        // model does not declare medium, prefer the closest effort below it
        // rather than jumping to high. Models with no declared efforts keep
        // `auto`, which is the only safe request.
        if matches!(configured, ProtocolReasoning::Automatic) {
            implicit_effort(capabilities).map_or(configured, |effort| ProtocolReasoning::Effort {
                effort: effort_name(effort).to_owned(),
            })
        } else {
            configured
        }
    };
    validate_reasoning(&setting, capabilities)?;
    Ok(setting)
}

/// Resolves the effective setting and maps it to the engine's request type.
pub(super) fn resolve_reasoning(
    requested: Option<&ProtocolReasoning>,
    configured: &serde_json::Value,
    capabilities: &ReasoningCapability,
) -> Result<ReasoningRequest, ServiceError> {
    let setting = effective_reasoning(requested, configured, capabilities)?;
    validate_reasoning(&setting, capabilities)
}

/// The effort an implicit `auto` resolves to.
///
/// Medium is the default. When the model does not declare it, the closest
/// lower effort avoids the top end; high is used only when it is the sole
/// declared effort.
fn implicit_effort(capabilities: &ReasoningCapability) -> Option<ReasoningEffort> {
    if !capabilities.supported {
        return None;
    }
    [
        ReasoningEffort::Medium,
        ReasoningEffort::Low,
        ReasoningEffort::Minimal,
        ReasoningEffort::High,
    ]
    .into_iter()
    .find(|effort| capabilities.efforts.contains(effort))
}

/// A reasoning setting that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum ReasoningError {
    /// A budget is not a positive integer.
    #[error("a reasoning budget must be a positive integer")]
    Budget,
    /// An effort object carries no effort.
    #[error("`reasoning.effort` must be a string")]
    Effort,
    /// The settings object names no recognised form.
    #[error("expected `auto`, `off`, an effort object or a budget object")]
    Shape,
    /// The value is not a string, number or object.
    #[error("expected a string, a number or an object")]
    Value,
    /// The setting names something this build does not know.
    #[error("unknown reasoning setting `{0}`; use `auto`, `off` an effort or a budget")]
    Unknown(String),
    /// The model does not allow turning reasoning off.
    #[error("the model does not allow turning reasoning off")]
    CannotDisable,
    /// The model has no reasoning at all.
    #[error("the model does not support reasoning; omit the setting or use `auto`")]
    Unsupported,
    /// The effort is not one this build knows.
    #[error("unknown effort `{effort}`; the model supports {supported}")]
    UnknownEffort {
        /// The effort that was asked for.
        effort: String,
        /// The efforts the model supports.
        supported: String,
    },
    /// The model does not accept a token budget.
    #[error("the model does not accept a reasoning token budget")]
    UnsupportedBudget,
    /// A budget of zero cannot be applied.
    #[error("the reasoning budget must be at least one token")]
    EmptyBudget,
    /// The budget is above the model's ceiling.
    #[error("the model accepts at most {max} reasoning tokens")]
    BudgetTooLarge {
        /// The ceiling.
        max: u32,
    },
    /// The model does not offer that effort.
    #[error("the model does not support effort `{effort}`; it supports {supported}")]
    UnavailableEffort {
        /// The effort that was asked for.
        effort: &'static str,
        /// The efforts the model supports.
        supported: String,
    },
}

/// Parses `reasoning.default` from the config.
pub(super) fn parse_configured_reasoning(
    value: &serde_json::Value,
) -> Result<ProtocolReasoning, ReasoningError> {
    match value {
        serde_json::Value::Null => Ok(ProtocolReasoning::Automatic),
        serde_json::Value::String(text) => parse_reasoning_name(text),
        serde_json::Value::Number(number) => {
            let tokens = number
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0)
                .ok_or(ReasoningError::Budget)?;
            Ok(ProtocolReasoning::Budget { tokens })
        }
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::String(kind)) = map.get("reasoning") {
                match kind.as_str() {
                    "automatic" | "auto" => return Ok(ProtocolReasoning::Automatic),
                    "disabled" | "off" => return Ok(ProtocolReasoning::Disabled),
                    "effort" => {
                        let effort = map
                            .get("effort")
                            .and_then(serde_json::Value::as_str)
                            .ok_or(ReasoningError::Effort)?;
                        return parse_reasoning_name(effort);
                    }
                    "budget" => {
                        let tokens = map
                            .get("tokens")
                            .and_then(serde_json::Value::as_u64)
                            .and_then(|value| u32::try_from(value).ok())
                            .filter(|value| *value > 0)
                            .ok_or(ReasoningError::Budget)?;
                        return Ok(ProtocolReasoning::Budget { tokens });
                    }
                    other => {
                        return Err(ReasoningError::Unknown(other.to_string()));
                    }
                }
            }
            if let Some(tokens) = map.get("budget").or_else(|| map.get("tokens")) {
                let tokens = tokens
                    .as_u64()
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| *value > 0)
                    .ok_or(ReasoningError::Budget)?;
                return Ok(ProtocolReasoning::Budget { tokens });
            }
            if let Some(effort) = map.get("effort").and_then(serde_json::Value::as_str) {
                return parse_reasoning_name(effort);
            }
            Err(ReasoningError::Shape)
        }
        _ => Err(ReasoningError::Value),
    }
}

/// Parses `auto`, `off` or one of Norte's effort names.
fn parse_reasoning_name(text: &str) -> Result<ProtocolReasoning, ReasoningError> {
    let normalized = text.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "auto" | "automatic" => Ok(ProtocolReasoning::Automatic),
        "off" | "none" | "disabled" => Ok(ProtocolReasoning::Disabled),
        _ => parse_reasoning_effort(text)
            .map(|effort| ProtocolReasoning::Effort {
                effort: effort_name(effort).to_owned(),
            })
            .ok_or_else(|| ReasoningError::Unknown(text.to_owned())),
    }
}

/// Maps an effort name to Norte's enum.
fn parse_reasoning_effort(name: &str) -> Option<ReasoningEffort> {
    match name.trim().to_ascii_lowercase().as_str() {
        "minimal" => Some(ReasoningEffort::Minimal),
        "low" => Some(ReasoningEffort::Low),
        "medium" => Some(ReasoningEffort::Medium),
        "high" => Some(ReasoningEffort::High),
        "xhigh" => Some(ReasoningEffort::XHigh),
        "max" => Some(ReasoningEffort::Max),
        _ => None,
    }
}

/// Checks one setting against the model's declared reasoning capabilities.
fn validate_reasoning(
    setting: &ProtocolReasoning,
    capabilities: &ReasoningCapability,
) -> Result<ReasoningRequest, ServiceError> {
    match setting {
        ProtocolReasoning::Automatic => Ok(ReasoningRequest::Automatic),
        ProtocolReasoning::Disabled => {
            if capabilities.supported && !capabilities.can_disable {
                return Err(ReasoningError::CannotDisable.into());
            }
            Ok(ReasoningRequest::Disabled)
        }
        ProtocolReasoning::Effort { effort } => {
            if !capabilities.supported {
                return Err(ReasoningError::Unsupported.into());
            }
            let Some(effort) = parse_reasoning_effort(effort) else {
                return Err(ReasoningError::UnknownEffort {
                    effort: effort.clone(),
                    supported: effort_choices(capabilities),
                }
                .into());
            };
            if !capabilities.efforts.contains(&effort) {
                return Err(ReasoningError::UnavailableEffort {
                    effort: effort_name(effort),
                    supported: effort_choices(capabilities),
                }
                .into());
            }
            Ok(ReasoningRequest::Effort(effort))
        }
        ProtocolReasoning::Budget { tokens } => {
            if !capabilities.supported || !capabilities.supports_budget {
                return Err(ReasoningError::UnsupportedBudget.into());
            }
            if *tokens == 0 {
                return Err(ReasoningError::EmptyBudget.into());
            }
            if let Some(max) = capabilities.max_budget
                && *tokens > max
            {
                return Err(ReasoningError::BudgetTooLarge { max }.into());
            }
            Ok(ReasoningRequest::Budget(*tokens))
        }
    }
}

/// The effort names a model accepts, for an error message.
fn effort_choices(capabilities: &ReasoningCapability) -> String {
    if capabilities.efforts.is_empty() {
        return "no explicit efforts (use `auto`)".to_owned();
    }
    capabilities
        .efforts
        .iter()
        .map(|effort| format!("`{}`", effort_name(*effort)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn effort_name(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Minimal => "minimal",
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
        ReasoningEffort::XHigh => "xhigh",
        ReasoningEffort::Max => "max",
        // A future level has no host spelling until this crate learns it.
        _ => "other",
    }
}

impl Service {
    /// The models the picker shows, as an event.
    pub(super) fn list_models_event(&self, request_id: u64) -> EventStream {
        single(
            request_id,
            None,
            ServerEventKind::ModelList {
                models: self.list_models(),
            },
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
            ServerEventKind::CatalogDetail { providers, models },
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
            ServerEventKind::CatalogUpdated { models },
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
        let spec = self
            .resolve_model_switch(&session, &provider, &model)
            .await?;
        match self.set_model(&session, spec).await {
            Ok(()) => Ok(single(
                request_id,
                Some(session),
                ServerEventKind::ModelChanged { provider, model },
            )),
            // A live turn owns the boundary. Accept the request now and keep it
            // durable; `start_turn` applies it when the session is idle.
            Err(ServiceError::Unsupported(_)) => {
                {
                    let mut sessions = self.lock_sessions();
                    let record = sessions
                        .get_mut(&session)
                        .ok_or_else(|| ServiceError::UnknownSession(session.to_string()))?;
                    record.pending_provider = Some(provider.clone());
                    record.pending_model = Some(model.clone());
                }
                self.persist(&session).await?;
                Ok(single(
                    request_id,
                    Some(session),
                    ServerEventKind::ModelQueued { provider, model },
                ))
            }
            Err(error) => Err(error),
        }
    }

    /// Resolves a provider and a model and checks them against the stored
    /// reasoning and budget before the switch is queued or applied.
    pub(super) async fn resolve_model_switch(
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
        self.ensure_model_supports_budget(session, &spec).await?;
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
            (record.reasoning.clone(), record.pending_reasoning.clone())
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
            record.spec = Some(spec);
            record.pending_provider = None;
            record.pending_model = None;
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
        let Some((provider, model)) = self.lock_sessions().get(key).and_then(|record| {
            Some((
                record.pending_provider.clone()?,
                record.pending_model.clone()?,
            ))
        }) else {
            return Ok(None);
        };
        let spec = match self.resolve_model_switch(key, &provider, &model).await {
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
                ServerEventKind::ModelChanged { provider, model },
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
            record.pending_provider = None;
            record.pending_model = None;
        }
        if let Err(error) = self.persist(key).await {
            tracing::warn!(session = %key, %error, "could not store the dropped model switch");
        }
    }
}
