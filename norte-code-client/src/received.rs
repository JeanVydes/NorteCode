//! A received event and its RAEP envelope metadata.

use norte_code_wire::ServerEvent;

/// A received event may lack a runtime ordinal. Its envelope ID remains authoritative.
pub type ReceivedEvent = ServerEvent<Option<u64>, raep_types::TurnId>;
/// A received event kind, with host ordinals only when actually reported.
pub type ReceivedKind = norte_code_wire::ServerEventKind<Option<u64>, raep_types::TurnId>;

/// One frame decoded for a client.
///
/// The event is the protocol-level fact; the rest is the envelope metadata a
/// UI needs to route it (which turn, which job, when, and where in the
/// stream it landed). Every client decodes through this, so no client can
/// drift from the protocol on its own.
#[derive(Clone, Debug, serde::Serialize)]
pub struct DecodedEvent {
    /// What happened.
    #[serde(flatten)]
    pub event: ReceivedEvent,
    /// The frame's position in the session stream, when the server sent one.
    pub seq: Option<u64>,
    /// The turn the frame belongs to, as the envelope names it.
    pub turn_id: Option<raep_types::TurnId>,
    /// The job the frame belongs to, as the envelope names it.
    pub job_id: Option<String>,
    /// The server's timestamp for the frame.
    pub timestamp: i64,
}

impl std::ops::Deref for DecodedEvent {
    type Target = ReceivedEvent;
    fn deref(&self) -> &Self::Target {
        &self.event
    }
}

impl From<ReceivedEvent> for DecodedEvent {
    fn from(event: ReceivedEvent) -> Self {
        Self {
            event,
            seq: None,
            turn_id: None,
            job_id: None,
            timestamp: 0,
        }
    }
}

impl DecodedEvent {
    pub(crate) fn stream_error(
        session: impl Into<Option<norte_code_wire::SessionKey>>,
        code: norte_code_wire::ErrorCode,
        message: String,
    ) -> Self {
        ReceivedEvent {
            request_id: 0,
            session: session.into(),
            kind: ReceivedKind::Error(norte_code_wire::ErrorEvent { code, message }),
        }
        .into()
    }
}
