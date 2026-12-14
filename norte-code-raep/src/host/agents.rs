//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

use crate::NorteCodeExtension;
use crate::payloads::payload;
use raep_types::{Envelope, StandardFrameType, WIRE_VERSION};
use serde_json::Value;

#[allow(clippy::wildcard_imports)]
#[allow(unused_imports)]
use super::*;
use capabilities::{
    AgentDetail, AgentVersion, AgentVersions, HelloPayload, InfoPayload, LimitsRef, ModelRef,
    ProtocolRef, ReadinessPayload, ReadinessStatus, advertised_capabilities, agent_capabilities,
    agent_profile_summary, configured_agent_model_refs,
};

use super::NorteCodeRaepHost;

impl NorteCodeRaepHost {
    /// The one principal that may administer this host.
    pub const ADMIN_PRINCIPAL: &'static str = "admin";

    /// Whether a principal may run host-wide operations.
    ///
    /// Deleting every session, installing a plugin or changing global
    /// configuration is not something a session owner can do to the host.
    /// A host with no authentication has one trust domain - the local user -
    /// and nothing to distinguish, so everyone is an administrator there.
    #[must_use]
    pub fn is_administrator(&self, principal: &str) -> bool {
        !self.authentication_enabled() || principal == Self::ADMIN_PRINCIPAL
    }

    /// Returns the `agent_summary` for every agent this host serves.
    ///
    /// Only the agents the principal may use are listed: an agent the
    /// configuration restricts to another principal is not advertised.
    #[must_use]
    pub fn agents(&self, principal: &str) -> Vec<Value> {
        self.runtime
            .agent_ids()
            .into_iter()
            .filter_map(|id| self.agent_summary(&id, principal).map(payload))
            .collect()
    }

    fn agent_summary(&self, id: &str, principal: &str) -> Option<norte_code_wire::AgentSummary> {
        if !self.principal_may_use_agent(principal, id) {
            return None;
        }
        let profile = self.runtime.profile(id).ok()?;
        let spec = self
            .runtime
            .service
            .configured_profile_spec(&profile)
            .ok()
            .flatten();
        let (provider, model) = configured_agent_model_refs(&profile, spec.as_ref());
        Some(norte_code_wire::AgentSummary {
            id: id.to_owned(),
            version: self.config.server_version.clone(),
            capabilities: agent_capabilities(spec.as_ref(), self.uploads_enabled()),
            profile: Some(agent_profile_summary(profile)),
            provider,
            model,
        })
    }

    /// Whether a principal may use an agent.
    ///
    /// The host has one trust domain today, so every authenticated principal
    /// may use every configured agent; the check is the one place a per-agent
    /// restriction would be added, so callers never assume it is open.
    #[must_use]
    pub fn principal_may_use_agent(&self, _principal: &str, agent_id: &str) -> bool {
        self.runtime.profile(agent_id).is_ok()
    }
    /// Returns one `agent_summary` and its latest version, or `None` when the
    /// agent is unknown.
    #[must_use]
    pub fn agent(&self, agent_id: &str, principal: &str) -> Option<Value> {
        Some(payload(AgentDetail {
            agent: self.agent_summary(agent_id, principal)?,
            latest_version: AgentVersion {
                version: &self.config.server_version,
                created_at: 0,
                deprecated: false,
            },
        }))
    }
    /// Returns the versions an agent has, or `None` when the agent is unknown.
    #[must_use]
    pub fn agent_versions(&self, agent_id: &str, principal: &str) -> Option<Value> {
        if !self.principal_may_use_agent(principal, agent_id) {
            return None;
        }
        Some(payload(AgentVersions {
            versions: vec![AgentVersion {
                version: &self.config.server_version,
                created_at: 0,
                deprecated: false,
            }],
        }))
    }
    /// Returns quota for one principal.
    ///
    /// Norte Code has no tenant quota store yet, so the answer is derived
    /// from what the host knows: sessions the principal owns, turns, and
    /// replay frames. The limits are the host's own configured limits;
    /// `used`/`remaining` come from in-memory counters.
    #[must_use]
    pub async fn quota(&self, principal: &str) -> Value {
        let sessions = {
            let state = self.principals.lock().await;
            state
                .session_owners
                .values()
                .filter(|owner| *owner == principal)
                .count() as u64
        };
        let (replay_frames, _) = match self.replay_total().await {
            Ok(total) => total,
            Err(error) => {
                tracing::warn!(%error, "could not read replay totals for quota report");
                (0, 0)
            }
        };
        let session_limit = 100_u64;
        let frame_limit = self.config.replay_capacity as u64;
        payload(norte_code_wire::QuotaReport {
            tenant: principal.to_owned(),
            period: norte_code_wire::QuotaPeriod { start: 0, end: 0 },
            dimensions: vec![
                norte_code_wire::QuotaDimension {
                    name: norte_code_wire::QuotaDimensionName::Sessions,
                    limit: session_limit,
                    used: sessions,
                    remaining: session_limit.saturating_sub(sessions),
                },
                norte_code_wire::QuotaDimension {
                    name: norte_code_wire::QuotaDimensionName::ReplayBufferEvents,
                    limit: frame_limit,
                    used: replay_frames,
                    remaining: frame_limit.saturating_sub(replay_frames),
                },
            ],
        })
    }
    /// Returns the RAEP handshake frame.
    #[must_use]
    pub fn hello(&self) -> Envelope<Value> {
        Envelope::new(
            standard(StandardFrameType::Hello),
            payload(HelloPayload {
                protocol: ProtocolRef {
                    name: "RAEP",
                    version: WIRE_VERSION,
                },
                server_version: &self.config.server_version,
                wire_versions: vec![WIRE_VERSION],
                capabilities: advertised_capabilities(self.uploads_enabled()),
                extensions: vec![NorteCodeExtension::Command.as_str()],
                limits: LimitsRef {
                    max_frame_bytes: self.config.max_frame_bytes,
                    replay_buffer_events: self.config.replay_capacity,
                    max_concurrent_jobs: self.config.max_concurrent_jobs,
                    job_output_retention_s: self.config.job_output_retention_s,
                    max_artifact_bytes: self.config.max_artifact_bytes,
                    max_upload_bytes: self.config.max_artifact_bytes,
                    max_inline_bytes: 0,
                    max_output_part_bytes: self.output_part_bytes_limit(),
                    max_prompt_bytes: 256 * 1024,
                    max_parts: 16,
                    max_queued_inputs: self.config.max_queued_inputs,
                    max_export_bytes: self.config.max_export_bytes,
                    export_ttl_s: self.config.export_ttl_s,
                },
                heartbeat_s: 20,
                draining: false,
                deprecations: Vec::new(),
            }),
            now_millis(),
        )
    }
    /// Returns discovery information for an HTTP info route.
    #[must_use]
    pub fn info(&self) -> Value {
        let default_model = match self
            .runtime
            .profile(&self.config.agent_id)
            .ok()
            .and_then(|_| self.runtime.service.default_spec())
        {
            Some(spec) => payload(ModelRef {
                provider: &spec.provider,
                model: &spec.model,
            }),
            None => Value::Null,
        };
        payload(InfoPayload {
            protocol: ProtocolRef {
                name: "RAEP",
                version: WIRE_VERSION,
            },
            server_version: &self.config.server_version,
            wire_versions: vec![WIRE_VERSION],
            capabilities: advertised_capabilities(self.uploads_enabled()),
            extensions: vec![NorteCodeExtension::Command.as_str()],
            limits: LimitsRef {
                max_frame_bytes: self.config.max_frame_bytes,
                replay_buffer_events: self.config.replay_capacity,
                max_concurrent_jobs: self.config.max_concurrent_jobs,
                job_output_retention_s: self.config.job_output_retention_s,
                max_artifact_bytes: self.config.max_artifact_bytes,
                max_upload_bytes: self.config.max_artifact_bytes,
                max_inline_bytes: 0,
                max_output_part_bytes: self.output_part_bytes_limit(),
                max_prompt_bytes: 256 * 1024,
                max_parts: 16,
                max_queued_inputs: self.config.max_queued_inputs,
                max_export_bytes: self.config.max_export_bytes,
                export_ttl_s: self.config.export_ttl_s,
            },
            agents: self.runtime.agent_ids(),
            default_agent: &self.config.agent_id,
            default_model,
        })
    }
    /// Returns readiness and basic operational counters for health probes.
    #[must_use]
    pub fn readiness(&self) -> Value {
        payload(ReadinessPayload {
            status: ReadinessStatus::Ready,
            agent_id: &self.config.agent_id,
            agents: self.runtime.agent_ids().len(),
            replay: true,
            artifacts: self.artifact_store.is_some(),
            limits: norte_code_wire::ReadinessLimits {
                max_connections: self.config.max_connections,
                command_timeout_ms: self.config.command_timeout_ms,
            },
        })
    }
}
