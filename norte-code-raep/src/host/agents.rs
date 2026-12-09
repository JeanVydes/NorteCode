//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

use crate::NorteCodeExtension;
use crate::payloads::payload;
use norte_code_wire::{ClientRequest, ClientRequestKind};
use raep_types::{Envelope, FrameType, StandardFrameType, WIRE_VERSION};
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
        let mut ids = self
            .services
            .iter()
            .filter(|(id, _)| self.principal_may_use_agent(principal, id))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        ids.sort();
        ids.into_iter()
            .map(|id| {
                let service = &self.services[&id];
                let (provider, model) = configured_agent_model_refs(service);
                let spec = service.default_spec();
                payload(norte_code_wire::AgentSummary {
                    id: id.clone(),
                    version: self.config.server_version.clone(),
                    capabilities: agent_capabilities(spec.as_ref(), self.uploads_enabled()),
                    provider,
                    model,
                    profile: Some(agent_profile_summary(service)),
                })
            })
            .collect()
    }
    /// Whether a principal may use an agent.
    ///
    /// The host has one trust domain today, so every authenticated principal
    /// may use every configured agent; the check is the one place a per-agent
    /// restriction would be added, so callers never assume it is open.
    #[must_use]
    pub fn principal_may_use_agent(&self, _principal: &str, agent_id: &str) -> bool {
        self.services.contains_key(agent_id)
    }
    /// Returns one `agent_summary` and its latest version, or `None` when the
    /// agent is unknown.
    #[must_use]
    pub fn agent(&self, agent_id: &str, principal: &str) -> Option<Value> {
        if !self.principal_may_use_agent(principal, agent_id) {
            return None;
        }
        let service = self.services.get(agent_id)?;
        let spec = service.default_spec();
        let (provider, model) = configured_agent_model_refs(service);
        Some(payload(AgentDetail {
            agent: norte_code_wire::AgentSummary {
                id: agent_id.to_owned(),
                version: self.config.server_version.clone(),
                capabilities: agent_capabilities(spec.as_ref(), self.uploads_enabled()),
                provider,
                model,
                profile: Some(agent_profile_summary(service)),
            },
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
            let state = self.state.lock().await;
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
            .services
            .get(&self.config.agent_id)
            .and_then(|service| service.default_spec())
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
            agents: self.services.keys().cloned().collect::<Vec<_>>(),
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
            agents: self.services.len(),
            replay: true,
            artifacts: self.artifact_store.is_some(),
            limits: norte_code_wire::ReadinessLimits {
                max_connections: self.config.max_connections,
                command_timeout_ms: self.config.command_timeout_ms,
            },
        })
    }
    /// Returns a structured telemetry report for operational dashboards.
    ///
    /// The command remains the source of truth for the records. This method
    /// adds stable aggregate counters without changing the streaming wire
    /// event consumed by existing clients.
    ///
    /// # Errors
    ///
    /// Returns an error when the telemetry command cannot be routed or its
    /// response cannot be serialized.
    pub async fn telemetry_report(
        &self,
        query: &norte_code_wire::request_query::RequestQuery,
        principal: &str,
    ) -> Result<Value, HostError> {
        let request = ClientRequest {
            request_id: 0,
            kind: ClientRequestKind::ListTelemetry {
                query: query.clone(),
            },
        };
        let frame = Envelope::new(
            FrameType::Extension(NorteCodeExtension::Command.as_str().to_owned()),
            serde_json::to_value(request)?,
            now_millis(),
        );
        let frames = self.handle_as(frame, Some(principal)).await?;
        // The telemetry records are the service's own `RequestRecord` struct
        // inside the canonical `service_data` payload: decode them through
        // the type instead of reading token counters by string key.
        let records: Vec<norte_code_core::request_record::RequestRecord> = frames
            .iter()
            .find_map(|frame| {
                let event: norte_code_wire::CanonicalEventPayload<
                    norte_code_wire::CanonicalServiceData<
                        Vec<norte_code_core::request_record::RequestRecord>,
                    >,
                > = serde_json::from_value(frame.payload.clone()).ok()?;
                matches!(
                    event.event,
                    norte_code_wire::CanonicalEvent::ServiceData {
                        kind: norte_code_wire::ServiceDataKind::Telemetry
                    }
                )
                .then_some(event.payload.data)
            })
            .unwrap_or_default();
        let mut input_tokens = 0_u64;
        let mut output_tokens = 0_u64;
        let mut cache_read_tokens = 0_u64;
        let mut cache_write_tokens = 0_u64;
        let mut errors = 0_u64;
        let mut cancelled = 0_u64;
        let mut duration_ms = 0_u64;
        let mut duration_samples = 0_u64;
        let mut cost_usd = 0.0_f64;
        for row in &records {
            input_tokens += row.input_tokens.unwrap_or(0);
            output_tokens += row.output_tokens.unwrap_or(0);
            cache_read_tokens += row.cache_read_tokens.unwrap_or(0);
            cache_write_tokens += row.cache_write_tokens.unwrap_or(0);
            if row
                .metadata
                .get("source")
                .and_then(serde_json::Value::as_str)
                != Some("history")
            {
                duration_ms = duration_ms.saturating_add(row.duration_ms);
                duration_samples = duration_samples.saturating_add(1);
            }
            cost_usd += row.cost_usd.unwrap_or(0.0);
            match row.status {
                norte_code_core::request_record::RequestStatus::Error => errors += 1,
                norte_code_core::request_record::RequestStatus::Cancelled => cancelled += 1,
                norte_code_core::request_record::RequestStatus::Ok
                | norte_code_core::request_record::RequestStatus::Reconstructed => {}
            }
        }
        let request_count = records.len();
        Ok(payload(norte_code_wire::TelemetryReport {
            session: None,
            records: records.clone(),
            summary: norte_code_wire::TelemetrySummary {
                requests: u64::try_from(request_count).unwrap_or(u64::MAX),
                errors,
                cancelled,
                duration_ms,
                duration_samples,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                cost_usd,
            },
        }))
    }
    /// The computed telemetry overview for a window.
    ///
    /// # Errors
    ///
    /// Returns an error when the command cannot be routed or its response
    /// cannot be serialized.
    pub async fn telemetry_overview(
        &self,
        window: norte_code_wire::TelemetryWindow,
        recent: Option<usize>,
        principal: &str,
    ) -> Result<Value, HostError> {
        let request = ClientRequest {
            request_id: 0,
            kind: ClientRequestKind::ListTelemetryOverview { window, recent },
        };
        let frame = Envelope::new(
            FrameType::Extension(NorteCodeExtension::Command.as_str().to_owned()),
            serde_json::to_value(request)?,
            now_millis(),
        );
        let frames = self.handle_as(frame, Some(principal)).await?;
        // The overview travels as the canonical service-data payload; decoding
        // through the kind keeps it apart from the raw telemetry rows.
        Ok(frames
            .iter()
            .find_map(|frame| {
                let event: norte_code_wire::CanonicalEventPayload<
                    norte_code_wire::CanonicalServiceData<Box<norte_code_wire::TelemetryOverview>>,
                > = serde_json::from_value(frame.payload.clone()).ok()?;
                matches!(
                    event.event,
                    norte_code_wire::CanonicalEvent::ServiceData {
                        kind: norte_code_wire::ServiceDataKind::TelemetryOverview
                    }
                )
                .then_some(event.payload.data)
            })
            .map(|overview| serde_json::to_value(overview.as_ref()))
            .transpose()?
            .unwrap_or(Value::Null))
    }
}
