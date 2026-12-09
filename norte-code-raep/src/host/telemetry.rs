//! Dashboard queries reconstructed from the service's typed request rows.
use super::{HostError, NorteCodeRaepHost, now_millis};
use crate::{NorteCodeExtension, payloads::payload};
use norte_code_core::request_record::RequestStatus;
use norte_code_wire::{ClientRequest, ClientRequestKind};
use raep_types::{Envelope, FrameType};
use serde_json::Value;

impl NorteCodeRaepHost {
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
            input_tokens = input_tokens.saturating_add(row.input_tokens.unwrap_or(0));
            output_tokens = output_tokens.saturating_add(row.output_tokens.unwrap_or(0));
            cache_read_tokens =
                cache_read_tokens.saturating_add(row.cache_read_tokens.unwrap_or(0));
            cache_write_tokens =
                cache_write_tokens.saturating_add(row.cache_write_tokens.unwrap_or(0));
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
            errors = errors.saturating_add(u64::from(matches!(row.status, RequestStatus::Error)));
            cancelled =
                cancelled.saturating_add(u64::from(matches!(row.status, RequestStatus::Cancelled)));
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
