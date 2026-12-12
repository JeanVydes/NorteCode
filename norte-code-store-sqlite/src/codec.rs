//! SQLite row codecs, including legacy conversation envelopes.
use super::{Fault, Session};
use serde::{Deserialize, Serialize};

pub(super) fn encode<T: Serialize>(value: &T, what: &str) -> std::result::Result<String, Fault> {
    serde_json::to_string(value).map_err(|error| Fault::Corrupt {
        what: what.to_owned(),
        reason: error.to_string(),
    })
}

pub(super) fn decode<T: serde::de::DeserializeOwned>(
    text: &str,
    what: &str,
) -> std::result::Result<T, Fault> {
    serde_json::from_str(text).map_err(|error| Fault::Corrupt {
        what: what.to_owned(),
        reason: error.to_string(),
    })
}

/// One closed-set value as the JSON text its column holds.
pub(super) fn encode_text<T: Serialize>(value: &T) -> std::result::Result<String, Fault> {
    encode(value, "column value")
}

/// A session as stored.
pub(super) fn encode_session(session: &Session) -> std::result::Result<String, Fault> {
    encode(session, "session")
}

/// A session as stored: either a bare session or a legacy envelope from when
/// grants were stored beside the session.
#[derive(Deserialize)]
struct SessionEnvelope {
    session: Session,
}

pub(super) fn decode_session(text: &str) -> std::result::Result<Session, Fault> {
    if let Ok(envelope) = decode::<SessionEnvelope>(text, "session envelope") {
        return Ok(envelope.session);
    }
    decode::<Session>(text, "session")
}
