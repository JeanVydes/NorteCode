//! Runtime-independent RAEP host adapter.

use std::collections::HashMap;
use std::sync::Arc;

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
mod approval_channel;
mod artifact_error;
mod artifacts;
mod attachment_registry;
pub(crate) mod attachments;
mod bounded_map;
mod bundle_store;
mod bundle_validation;
pub(crate) mod capabilities;
mod config_accessors;
mod configuration;
mod create_session;
mod emission;
mod emit;
mod event_mapping;
mod exports;
mod extension_command;
mod frame_extension;
mod frames;
mod history;
mod host_config;
mod host_error;
mod imports;
mod plugin_steering;
mod public_projection;
mod telemetry;

pub use artifact_error::ArtifactError;
pub use frame_extension::FrameExtension;
pub use host_config::HostConfig;
#[cfg(test)]
pub(crate) use host_config::env_limit;
pub use host_error::{HostError, ServiceFailure};
mod input;
mod input_validation;
mod jobs;
mod modalities;
mod overrides;
pub(crate) mod payloads;
mod plugin_commands;
mod plugin_operations;
mod plugin_reload;
mod queue;
mod replay_access;
mod request_cache;
mod requests;
mod service_events;
mod session_artifacts;
mod session_attach;
pub(crate) mod session_keys;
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
pub(crate) use request_cache::RequestCache;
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
#[derive(Clone)]
pub struct NorteCodeRaepHost {
    runtime: Arc<crate::runtime::AgentRuntime>,
    config: Arc<HostConfig>,
    principals: Arc<Mutex<PrincipalDirectory>>,
    transfers: Arc<Mutex<BundleTransfers>>,
    leases: Arc<attachment_registry::AttachmentRegistry>,
    state: Arc<Mutex<ProtocolJournal>>,
    events: broadcast::Sender<Envelope<Value>>,
    replay: Arc<dyn norte_code_core::replay::ReplayJournal>,
    writers: Arc<emission::Writers>,
    artifact_store: Option<Arc<dyn ArtifactStore>>,
    upload_index: Option<Arc<dyn UploadIndex>>,
    connections: Arc<Semaphore>,
    turn_handles: Arc<turn_handles::TurnHandles>,
    shutdown: Arc<turn_handles::Shutdown>,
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
        runtime: crate::runtime::AgentRuntime,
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
        runtime
            .service
            .configure_job_limits(config.max_concurrent_jobs, config.job_output_retention_s);
        runtime
            .service
            .configure_subagent_limit(config.max_concurrent_subagents_global);
        let max_connections = config.max_connections;
        let (events, _) = broadcast::channel(config.replay_capacity.max(16));
        Ok(Self {
            runtime: Arc::new(runtime),
            config: Arc::new(config),
            principals: Arc::default(),
            transfers: Arc::default(),
            leases: Arc::default(),
            state: Arc::new(Mutex::new(ProtocolJournal::default())),
            events,
            replay,
            writers: Arc::default(),
            artifact_store: None,
            upload_index: None,
            connections: Arc::new(Semaphore::new(max_connections)),
            turn_handles: Arc::default(),
            shutdown: Arc::default(),
            plugin_host: None,
        })
    }

    /// Gives plugins a way to ask this host about the current session.
    #[must_use]
    pub(crate) fn with_plugin_host(
        mut self,
        plugin_host: Arc<PluginHostAdapter>,
    ) -> Result<Self, norte_code_agent::ServiceError> {
        self.runtime
            .service
            .bind_plugin_configuration(Arc::new(plugin_reload::RegistryConfig(
                plugin_host.clone(),
                Arc::downgrade(&self.runtime.service),
            )))?;
        self.plugin_host = Some(plugin_host);
        Ok(self)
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
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<Envelope<Value>> {
        self.events.subscribe()
    }

    pub(crate) fn close_turn_admission(&self) {
        self.turn_handles.close_admission();
    }

    /// Stop new forwarders and plugin steering, settle admitted steering, then
    /// drain all accepted replay writes. Safe to call again after cancellation.
    pub async fn shutdown_turn_streams(&self) {
        self.shutdown.wait(&self.turn_handles, &self.writers).await;
    }

    pub(crate) fn spawn_http_turn(
        &self,
        work: impl std::future::Future<Output = ()> + Send + 'static,
    ) {
        self.turn_handles.spawn(work);
    }

    pub(crate) fn detach_stream(&self, session: &str, attachment: &raep_types::FrameId) {
        self.leases.release(session, attachment);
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
