//! Durable messages awaiting a turn boundary.

use norte::MediaPart;
use norte_code_wire::Attachment;
use serde::{Deserialize, Deserializer, Serialize};

/// A steering message on its way to the model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Steered {
    /// The name the client gave the message, or the one the service made.
    pub id: String,
    /// The text the model reads.
    pub text: String,
    /// The media parts the model reads, resolved before the message waited.
    ///
    /// The interceptor does not hold the blob store, so the service resolves
    /// the attachments while the turn the message joins is still running.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<MediaPart>,
    /// The attachments behind the parts, for a message that starts a turn
    /// instead of joining one: that turn resolves them itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Where the message came from, recorded in the history with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<norte_code_wire::MessageOrigin>,
}

impl Steered {
    /// A message with a name.
    #[must_use]
    pub fn new(
        id: String,
        text: String,
        parts: Vec<MediaPart>,
        attachments: Vec<Attachment>,
    ) -> Self {
        Self {
            id,
            text,
            parts,
            attachments,
            origin: None,
        }
    }

    /// The same message, recording where it came from.
    #[must_use]
    pub fn from(mut self, origin: norte_code_wire::MessageOrigin) -> Self {
        self.origin = Some(origin);
        self
    }
}

impl<'de> Deserialize<'de> for Steered {
    /// Reads a message, accepting the shapes where media was not carried.
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Shape {
            Named {
                id: String,
                text: String,
                #[serde(default)]
                parts: Vec<MediaPart>,
                #[serde(default)]
                attachments: Vec<Attachment>,
                #[serde(default)]
                origin: Option<norte_code_wire::MessageOrigin>,
            },
            Text(String),
        }
        Ok(match Shape::deserialize(deserializer)? {
            Shape::Named {
                id,
                text,
                parts,
                attachments,
                origin,
            } => Self {
                id,
                text,
                parts,
                attachments,
                origin,
            },
            Shape::Text(text) => Self {
                id: String::new(),
                text,
                parts: Vec::new(),
                attachments: Vec::new(),
                origin: None,
            },
        })
    }
}
