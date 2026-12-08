//! One provider request, as the telemetry ledger keeps it.

/// How one request ended.
///
/// It is the wire's own status: the event that carries telemetry names the
/// same set of outcomes, so the row and the payload cannot drift apart.
pub use norte_code_wire::RequestStatus;

/// One provider request, with everything a local telemetry report needs.
///
/// It is the wire's own row: the host writes it, a client reads it, and the
/// ledger stores it, so there is one shape of a request and not two that have
/// to be converted field by field.
pub use norte_code_wire::TelemetryRecord as RequestRecord;
