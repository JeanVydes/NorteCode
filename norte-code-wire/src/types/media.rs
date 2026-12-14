//! Attachment, content, and media reference representations.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One piece of media travelling with a message.
///
/// Local clients may provide `path`; remote clients should provide `blob` after
/// uploading through the host. The latter avoids shared-filesystem assumptions
/// and lets the service use its content-addressed store directly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    /// The path to a local file, for in-process clients.
    #[serde(default)]
    pub path: String,
    /// A content-addressed blob already stored by the host, as its lowercase
    /// hex digest.
    ///
    /// It is the string the wire carries and not the server's parsed id: this
    /// crate is the shapes, and putting a parser here would be a parser every
    /// client has to agree with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    /// The media type, as `type/subtype`.
    pub mime: String,
    /// What the client called it, for a person reading the transcript.
    pub name: String,
    /// Media duration in milliseconds, for audio or video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Client-provided transcript for audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
}

/// One kind of content a model accepts or produces.
///
/// It is Norte's own enum, not a copy: the catalogue, the host and the clients
/// all name the same type, so a modality the engine adds reaches every one of
/// them at once instead of being mapped between two spellings.
///
/// `File` in a catalogue entry is Norte's `Document`, which is what a PDF is.
pub use norte::{MediaKind, Modality};

/// Where a media part's bytes live.
///
/// Adjacently tagged, as the engine writes it: `tag = "source"` alone cannot
/// hold a variant whose payload is a string or the bytes themselves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "source", content = "value")]
pub enum MediaSource {
    /// Bytes held in the blob store, as their lowercase hex digest.
    Blob(String),
    /// A URL the provider fetches itself.
    Url(String),
    /// A file the provider already holds.
    ProviderFile(ProviderFileRef),
    /// The bytes themselves, base64 in JSON.
    #[serde(with = "bytes_base64")]
    Inline(Vec<u8>),
}

/// A file a provider holds, so its bytes need not travel again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderFileRef {
    /// The provider that holds the file.
    pub provider: String,
    /// The provider's id for the file.
    pub file_id: String,
    /// When the reference stops being usable, in RFC 3339, where it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// Durable fallback for the bytes, so an expired reference can be revived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
}

/// Descriptive fields a media part may carry. Every one is optional.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaMetadata {
    /// Length in milliseconds, for audio and video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Pixel width, for images and video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Pixel height, for images and video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// A transcript the provider produced for audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// Anything else the provider sent, under its own key.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub extension: std::collections::BTreeMap<String, Value>,
}

impl MediaPart {
    /// The bytes, when they travel inline.
    #[must_use]
    pub fn inline_bytes(&self) -> &[u8] {
        match &self.source {
            MediaSource::Inline(bytes) => bytes,
            MediaSource::Blob(_) | MediaSource::Url(_) | MediaSource::ProviderFile(_) => &[],
        }
    }
}

/// One piece of media in a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaPart {
    /// The kind of media.
    pub kind: norte::MediaKind,
    /// Where the bytes live.
    pub source: MediaSource,
    /// The media type, as `type/subtype`.
    pub mime: String,
    /// The descriptive fields.
    #[serde(default)]
    pub metadata: MediaMetadata,
}

/// Base64 in JSON, the encoding the engine writes inline media with.
mod bytes_base64 {
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        base64::engine::general_purpose::STANDARD
            .decode(value)
            .map_err(serde::de::Error::custom)
    }
}
