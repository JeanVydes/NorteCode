//! A received event and its local presentation metadata.

use norte_code_wire::ServerEvent;

/// A received event may lack a runtime ordinal. The public identifier is not a runtime ordinal.
pub type ReceivedEvent = ServerEvent<Option<u64>, norte_code_wire::PublicTurnId>;
/// A received event kind, with host ordinals only when actually reported.
pub type ReceivedKind =
    norte_code_wire::ServerEventKind<Option<u64>, norte_code_wire::PublicTurnId>;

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
    /// The turn the frame belongs to, if the domain projection names it.
    pub turn_id: Option<norte_code_wire::PublicTurnId>,
    /// The job the frame belongs to, if the domain projection names it.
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
