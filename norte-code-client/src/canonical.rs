use serde_json::Value;

use crate::error::ClientError;
pub(crate) use norte_code_wire::canonical_payloads::*;
pub(crate) use norte_code_wire::{
    CanonicalContextState, CanonicalEvent, CanonicalRetryState, CanonicalTurnState,
};

/// A canonical payload, decoded once into the pieces every arm needs.
///
/// The tag is an enum, the fields are read by serde into typed structs per
/// arm, and there is no `payload.get("...")` anywhere: a renamed wire field
/// is a serde error naming the field.
#[derive(Debug)]
pub(crate) struct CanonicalPayload {
    pub(crate) kind: CanonicalEvent,
    pub(crate) value: Value,
}

impl CanonicalPayload {
    pub(crate) fn from_value(payload: Value) -> Result<Self, ClientError> {
        let kind = CanonicalEvent::decode(&payload)
            .ok_or_else(|| ClientError::new("unsupported or invalid RAEP canonical event"))?;
        Ok(Self {
            kind,
            value: payload,
        })
    }

    /// Decode a strict body after recognizing and consuming its canonical discriminator.
    pub(crate) fn into_body<T: serde::de::DeserializeOwned>(mut self) -> Result<T, ClientError> {
        if let Some(fields) = self.value.as_object_mut() {
            fields.remove("event");
        }
        serde_json::from_value(self.value)
            .map_err(|error| ClientError::new(format!("invalid RAEP canonical payload: {error}")))
    }

    /// Decodes the whole payload into `T`.
    pub(crate) fn decode<T: serde::de::DeserializeOwned>(&self) -> Result<T, ClientError> {
        serde_json::from_value(self.value.clone())
            .map_err(|error| ClientError::new(format!("invalid RAEP canonical payload: {error}")))
    }
}
