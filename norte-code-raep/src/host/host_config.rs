//! The host's configuration, independent of the HTTP listener.

use std::collections::HashMap;

use norte_code_protocol::config::RaepLimitsConfig;

const DEFAULT_REPLAY_CAPACITY: usize = 2_000;
const DEFAULT_MAX_CONNECTIONS: usize = 64;

fn usize_limit(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

pub(crate) fn env_limit(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

/// Host configuration independent of the HTTP listener.
#[derive(Clone, Debug)]
pub struct HostConfig {
    /// Agent identifier accepted during attachment.
    pub agent_id: String,
    /// Advertised server version.
    pub server_version: String,
    /// Broadcast channel capacity for live frames.
    pub replay_capacity: usize,
    /// Directory holding one replay file per session.
    pub replay_dir: std::path::PathBuf,
    /// Optional path of the retired file-based session pins.
    pub legacy_pins_dir: Option<std::path::PathBuf>,
    /// Maximum bytes retained per session's replay file.
    pub replay_bytes: u64,
    /// Maximum number of concurrently running jobs per session.
    pub max_concurrent_jobs: usize,
    /// Duration for which terminal job output remains queryable.
    pub job_output_retention_s: u64,
    /// Maximum number of command results retained for idempotent retries.
    pub idempotency_capacity: usize,
    /// Maximum user inputs queued behind an active turn.
    pub max_queued_inputs: usize,
    /// Maximum frame size advertised to clients.
    pub max_frame_bytes: u64,
    /// Optional bearer token required by operational HTTP routes.
    pub auth_token: Option<String>,
    /// Optional bearer-token to principal mappings for multi-user ownership.
    pub auth_principals: HashMap<String, String>,
    /// Browser origins allowed to call the HTTP API.
    ///
    /// A request that carries `Origin` is rejected unless the value is listed
    /// here. A non-browser client sends no `Origin` and is unaffected.
    pub allowed_origins: Vec<String>,
    /// Maximum size accepted for one uploaded artifact.
    pub max_artifact_bytes: usize,
    /// Maximum size of one portable session bundle.
    pub max_export_bytes: usize,
    /// Lifetime of generated portable bundles.
    pub export_ttl_s: u64,
    /// Maximum concurrent WebSocket and SSE connections.
    pub max_connections: usize,
    /// Maximum time spent handling one command, in milliseconds.
    pub command_timeout_ms: u64,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            agent_id: "norte-code".to_owned(),
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
            replay_capacity: env_limit("NORTE_CODE_REPLAY_CAPACITY", DEFAULT_REPLAY_CAPACITY),
            // A host embedded without a database (tests, tooling) must not
            // write into the source tree. The server binary points this at
            // the database's directory.
            replay_dir: std::env::temp_dir().join("norte-code-replay"),
            legacy_pins_dir: None,
            replay_bytes: 8 * 1024 * 1024,
            max_concurrent_jobs: 8,
            job_output_retention_s: 86_400,
            idempotency_capacity: 4_096,
            max_queued_inputs: 8,
            max_frame_bytes: 1024 * 1024,
            auth_token: None,
            auth_principals: HashMap::new(),
            allowed_origins: vec![
                "http://localhost:8080".to_owned(),
                "http://127.0.0.1:8080".to_owned(),
            ],
            max_artifact_bytes: 16 * 1024 * 1024,
            max_export_bytes: 64 * 1024 * 1024,
            export_ttl_s: 3600,
            max_connections: env_limit("NORTE_CODE_MAX_CONNECTIONS", DEFAULT_MAX_CONNECTIONS),
            command_timeout_ms: 120_000,
        }
    }
}

impl HostConfig {
    /// Builds a host configuration from the validated service limits.
    ///
    /// The replay capacity and connection count keep their legacy environment
    /// overrides. Storage and auth fields keep their defaults for the caller
    /// to replace.
    #[must_use]
    pub fn from_limits(agent_id: String, limits: &RaepLimitsConfig) -> Self {
        Self {
            agent_id,
            replay_capacity: env_limit("NORTE_CODE_REPLAY_CAPACITY", limits.replay_capacity),
            replay_bytes: limits.replay_bytes,
            max_concurrent_jobs: limits.max_concurrent_jobs,
            job_output_retention_s: limits.job_output_retention_s,
            idempotency_capacity: limits.idempotency_capacity,
            max_queued_inputs: limits.max_queued_inputs,
            max_frame_bytes: limits.max_frame_bytes,
            max_artifact_bytes: usize_limit(limits.max_artifact_bytes),
            max_export_bytes: usize_limit(limits.max_export_bytes),
            export_ttl_s: limits.export_ttl_s,
            max_connections: env_limit("NORTE_CODE_MAX_CONNECTIONS", limits.max_connections),
            command_timeout_ms: limits.command_timeout_ms,
            ..Self::default()
        }
    }
}
