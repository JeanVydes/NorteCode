//! Runtime-independent RAEP host adapter.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use norte_code_agent::Service;
use norte_code_wire::{ClientRequestKind, SessionKey};
use raep_types::{Envelope, StandardFrameType};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use tokio::sync::{Mutex, Semaphore, broadcast};

use crate::payloads::payload;
use norte_code_plugin_host::PluginHostAdapter;

mod agents;
mod artifact_error;
mod artifacts;
pub(crate) mod attachments;
mod bounded_map;
mod bundle_store;
mod bundle_validation;
pub(crate) mod capabilities;
mod config_accessors;
mod configuration;
mod emit;
mod event_mapping;
mod exports;
mod frame_extension;
mod frames;
mod history;
mod host_config;
mod host_error;
mod imports;

pub use artifact_error::ArtifactError;
pub use frame_extension::FrameExtension;
pub use host_config::HostConfig;
#[cfg(test)]
pub(crate) use host_config::env_limit;
pub use host_error::{HostError, ServiceFailure};
mod input;
mod input_validation;
mod modalities;
#[cfg(test)]
pub(crate) use history::order_history;
mod jobs;
mod overrides;
pub(crate) mod payloads;
mod queue;
pub(crate) mod replay;
mod replay_access;
mod requests;
mod service_events;
mod session_artifacts;
mod session_attach;
mod session_keys;
mod session_routing;
mod sessions;
pub(crate) mod stores;
pub(crate) mod turn_admission;
mod turn_book;
mod turn_control;
pub(crate) mod turn_handles;
mod turn_shaping;
mod turns;
mod user_input;

pub(crate) use bundle_validation::*;
pub(crate) use event_mapping::*;
pub(crate) use input::*;
pub(crate) use input_validation::*;
pub(crate) use jobs::job_finished_payload;
#[cfg(test)]
pub(crate) use jobs::job_output_from_index;
pub(crate) use modalities::*;
pub(crate) use norte_code_core::time::now_millis;
pub(crate) use norte_code_wire::{
    ExportRequest, ForkRequest, HistoryGetRequest, JobListRequest, RewindRequest,
};
pub(crate) use overrides::*;
pub(crate) use requests::*;

#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use capabilities::*;
use norte_code_core::uploads::UploadIndex;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use payloads::*;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use replay::*;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use stores::*;

pub(crate) fn client_id_from_frame(frame: &Envelope<Value>) -> Option<String> {
    FrameExtension::of(frame.ext.as_ref())
        .client_id()
        .map(str::to_owned)
}

pub(crate) fn set_frame_client_id(frame: &mut Envelope<Value>, client_id: &str) {
    FrameExtension::set_client_id(&mut frame.ext, client_id);
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct QueuedTurnStatePayload {
    state: raep_types::TurnState,
}

/// A Norte Code service exposed through the RAEP wire.
pub struct NorteCodeRaepHost {
    service: Arc<Service>,
    services: HashMap<String, Arc<Service>>,
    config: HostConfig,
    state: Mutex<HostState>,
    pub(crate) create_session_lock: Mutex<()>,
    events: broadcast::Sender<Envelope<Value>>,
    replay: Arc<dyn norte_code_core::replay::ReplayJournal>,
    emission_locks: std::sync::Mutex<HashMap<String, Weak<Mutex<()>>>>,
    artifact_store: Option<Arc<dyn ArtifactStore>>,
    upload_index: Option<Arc<dyn UploadIndex>>,
    connections: Arc<Semaphore>,
    turn_handles: Arc<turn_handles::TurnHandles>,
    pub(crate) plugin_host: Option<Arc<PluginHostAdapter>>,
}

pub(crate) fn summarize_plugin_updates(
    results: Vec<(String, Result<String, String>)>,
) -> Result<String, String> {
    let updated = results
        .iter()
        .filter_map(|(_, result)| result.as_ref().ok())
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let failures = results
        .into_iter()
        .filter_map(|(plugin, result)| result.err().map(|error| format!("{plugin}: {error}")))
        .collect::<Vec<_>>();
    if failures.is_empty() {
        return Ok(updated);
    }
    let successful = if updated.is_empty() {
        String::new()
    } else {
        format!(" Updated successfully: {updated}.")
    };
    Err(format!(
        "Plugin update failed: {}.{successful}",
        failures.join("; ")
    ))
}

impl NorteCodeRaepHost {
    /// Creates a host around the server-owned Norte Code service.
    ///
    /// `replay` is the journal the composition root chose: this adapter never
    /// opens a backend of its own, so a host cannot end up with two replay
    /// files for the same sessions.
    ///
    /// # Errors
    ///
    /// Returns an error when the configured agent identifier is empty or the
    /// replay capacity is zero.
    pub fn new(
        service: Arc<Service>,
        config: HostConfig,
        replay: Arc<dyn norte_code_core::replay::ReplayJournal>,
    ) -> Result<Self, HostError> {
        if config.agent_id.is_empty() {
            return Err(HostError::InvalidFrame(
                "agent_id must not be empty".to_owned(),
            ));
        }
        if config.replay_capacity == 0 {
            return Err(HostError::InvalidFrame(
                "replay_capacity must be positive".to_owned(),
            ));
        }
        if config.max_queued_inputs == 0 {
            return Err(HostError::InvalidFrame(
                "max_queued_inputs must be positive".to_owned(),
            ));
        }
        if config.max_connections == 0 {
            return Err(HostError::InvalidFrame(
                "max_connections must be positive".to_owned(),
            ));
        }
        if config.max_export_bytes == 0 || config.export_ttl_s == 0 {
            return Err(HostError::InvalidFrame(
                "export size and TTL limits must be positive".to_owned(),
            ));
        }
        service.configure_job_limits(config.max_concurrent_jobs, config.job_output_retention_s);
        let max_connections = config.max_connections;
        let (events, _) = broadcast::channel(config.replay_capacity.max(16));
        Ok(Self {
            services: HashMap::from([(config.agent_id.clone(), Arc::clone(&service))]),
            service,
            config,
            state: Mutex::new(HostState::default()),
            create_session_lock: Mutex::new(()),
            events,
            replay,
            emission_locks: std::sync::Mutex::new(HashMap::new()),
            artifact_store: None,
            upload_index: None,
            connections: Arc::new(Semaphore::new(max_connections)),
            turn_handles: Arc::new(turn_handles::TurnHandles::default()),
            plugin_host: None,
        })
    }

    /// Creates a host exposing several named agent services.
    ///
    /// The entry named by `config.agent_id` is the default used by
    /// connection-scoped requests and by clients that do not name an agent.
    ///
    /// # Errors
    ///
    /// Returns an error when the configured default agent is not present.
    pub fn with_agents(
        services: HashMap<String, Arc<Service>>,
        config: HostConfig,
        replay: Arc<dyn norte_code_core::replay::ReplayJournal>,
    ) -> Result<Self, HostError> {
        let service = services.get(&config.agent_id).cloned().ok_or_else(|| {
            HostError::InvalidFrame(format!(
                "no service configured for agent `{}`",
                config.agent_id
            ))
        })?;
        let mut host = Self::new(service, config, replay)?;
        for service in services.values() {
            service.configure_job_limits(
                host.config.max_concurrent_jobs,
                host.config.job_output_retention_s,
            );
        }
        host.services = services;
        Ok(host)
    }

    /// Gives plugins a way to ask this host about the current session.
    #[must_use]
    pub(crate) fn with_plugin_host(mut self, plugin_host: Arc<PluginHostAdapter>) -> Self {
        self.plugin_host = Some(plugin_host);
        self
    }

    /// Connects delayed plugin messages to the service and RAEP event stream.
    pub(crate) fn bind_plugin_steering(self: &Arc<Self>) {
        let Some(plugin_host) = &self.plugin_host else {
            return;
        };
        let weak_resolver_host = Arc::downgrade(self);
        let weak_reader_host = Arc::downgrade(self);
        let weak_steerer_host = Arc::downgrade(self);
        let runtime = tokio::runtime::Handle::current();
        plugin_host.set_session_access(
            move |engine_session| {
                weak_resolver_host
                    .upgrade()?
                    .service_session_for_engine_id(engine_session)
                    .map(|(_, session)| session)
            },
            move |session| {
                let Some(host) = weak_reader_host.upgrade() else {
                    return norte_code_plugin_host::SessionView::default();
                };
                let Ok(service) = host.service_for_session(session.as_str()) else {
                    return norte_code_plugin_host::SessionView::default();
                };
                norte_code_plugin_host::SessionView {
                    title: service.session_title(session),
                    context_usage: service.session_context(session),
                }
            },
            move |session, text| {
                let Some(host) = weak_steerer_host.upgrade() else {
                    return false;
                };
                let Ok(service) = host.service_for_session(session.as_str()) else {
                    return false;
                };
                let weak_task_host = Arc::downgrade(&host);
                let session_id = session.as_str().to_owned();
                drop(host);
                runtime.spawn(async move {
                    let turn_id = format!("timer:{}", uuid::Uuid::new_v4());
                    match service
                        .steer_input(0, &session, &turn_id, text, Vec::new())
                        .await
                    {
                        Ok(norte_code_agent::SteerOutcome::Injected) => {}
                        Ok(norte_code_agent::SteerOutcome::Started(events)) => {
                            if let Some(host) = weak_task_host.upgrade()
                                && let Err(error) = host
                                    .collect_service_events(&session_id, events)
                                    .await
                            {
                                tracing::warn!(%error, session = %session_id, "scheduled plugin message stream failed");
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error, session = %session_id, "scheduled plugin message could not be delivered");
                        }
                    }
                });
                true
            },
        );
    }

    fn service_session_for_engine_id(
        &self,
        engine_session: norte::SessionId,
    ) -> Option<(Arc<Service>, norte_code_wire::SessionKey)> {
        let mut fallback = None;
        for (agent_id, service) in &self.services {
            let Some(session) = service.session_key_for_engine_id(engine_session) else {
                continue;
            };
            if service.stored_agent_profile(&session).flatten().as_deref() == Some(agent_id) {
                return Some((Arc::clone(service), session));
            }
            fallback.get_or_insert_with(|| (Arc::clone(service), session));
        }
        fallback
    }

    /// Enables durable storage for client-uploaded artifacts.
    #[must_use]
    pub fn with_artifact_store(mut self, artifact_store: Arc<dyn ArtifactStore>) -> Self {
        self.artifact_store = Some(artifact_store);
        self
    }

    /// Enables session-scoped uploads with durable metadata.
    #[must_use]
    pub fn with_upload_index(mut self, upload_index: Arc<dyn UploadIndex>) -> Self {
        self.upload_index = Some(upload_index);
        self
    }

    /// Returns a receiver for live frames emitted by any attached connection.
    pub fn subscribe(&self) -> broadcast::Receiver<Envelope<Value>> {
        self.events.subscribe()
    }

    pub(crate) fn track_turn(
        &self,
        key: turn_handles::TurnKey,
        handle: tokio::task::JoinHandle<()>,
    ) {
        self.turn_handles.insert(key, handle);
    }

    pub(crate) fn finish_tracked_turn(&self, key: &turn_handles::TurnKey) {
        self.turn_handles.finish(key);
    }

    pub(crate) async fn detach_stream(&self, session: &str, attachment: &raep_types::FrameId) {
        let mut state = self.state.lock().await;
        if let Some(attachments) = state.attachments.get_mut(session) {
            attachments.close(attachment);
            if attachments.current().is_none() {
                state.attachments.remove(session);
            }
        }
    }

    /// Spawns the drain from the service's delegation events into this
    /// host's frame broadcast (RFC 8.2.10).
    ///
    /// The service emits `ChildSessionStarted/Updated` and
    /// `DelegatorStateChanged` on its own broadcast when a child is spawned
    /// or its delegator is suspended; the host turns each one into the
    /// standard frame on the parent's stream, with the same `seq` ordering
    /// as every other frame of that session. Without this drain the events
    /// would sit in the service's channel with no reader.
    ///
    /// # Errors
    ///
    /// Returns an error when the delegation receiver has already been taken:
    /// the host takes it exactly once, at startup.
    pub fn spawn_delegation_drain(self: &Arc<Self>) -> Result<(), HostError> {
        let receiver = self.service.delegation_rx_take().ok_or_else(|| {
            HostError::InvalidFrame("delegation receiver already taken".to_owned())
        })?;
        let host = Arc::clone(self);
        tokio::spawn(async move {
            let mut receiver = receiver;
            loop {
                match receiver.recv().await {
                    Ok(event) => {
                        let session_id = event
                            .session
                            .as_ref()
                            .map_or_else(String::new, |key| key.as_str().to_owned());
                        if session_id.is_empty() {
                            continue;
                        }
                        let turn_ended = host.track_detached_turn_event(&session_id, &event).await;
                        if let Err(error) = host.emit_event(&session_id, event).await {
                            tracing::warn!(%error, session = %session_id, "delegation event could not be emitted");
                        }
                        if turn_ended
                            && let Some(next) = host.reserve_next_queued_turn(&session_id).await
                            && let Err(error) = host.start_queued_turn(&session_id, next).await
                        {
                            tracing::warn!(%error, session = %session_id, "queued turn could not start after detached turn");
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(lost)) => {
                        tracing::warn!(lost, "delegation event stream lagged; frames were dropped");
                    }
                }
            }
        });
        Ok(())
    }

    async fn current_seq(&self, session_id: &str) -> u64 {
        self.state
            .lock()
            .await
            .sequences
            .get(session_id)
            .copied()
            .unwrap_or(0)
    }
}

#[cfg(test)]
#[path = "../tests/flows/host.rs"]
mod tests;
