//! Shared telemetry snapshots used by the run loop and views.

use std::sync::Arc;

/// A telemetry overview shared without copying its buckets.
pub(crate) type SharedTelemetry = Arc<norte_code_wire::TelemetryOverview>;
