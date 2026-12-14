//! The host's `read` tool: text goes to the model as text, an image goes to it
//! as an image.
//!
//! The text path is Norte's [`ReadTool`], which already pages, greps and
//! refuses binary content. What this adds is the image case: a picture is not a
//! file to spray into the prompt, it is a media part the model can only take if
//! it declares image input. When it does not, the call fails and says so.

use std::sync::Arc;

use async_trait::async_trait;
use norte::{
    BlobStore, GenerationCapabilities, MediaKind, MediaPart, MediaSource, MimeType, Modality,
    Result, ToolContext, ToolMetadata as _, ToolOutput,
};
use norte_tools::files::FileSystem;
use norte_tools::{ReadLimits, ReadRequest, ReadTool};

use super::plugin_messages::{PendingToolMessage, PluginMessages};

/// A file extension and magic-byte prefix that together name an image.
struct ImageFormat {
    mime: &'static str,
    extensions: &'static [&'static str],
    magic: &'static [u8],
}

const IMAGE_FORMATS: &[ImageFormat] = &[
    ImageFormat {
        mime: "image/png",
        extensions: &["png"],
        magic: b"\x89PNG\r\n\x1a\n",
    },
    ImageFormat {
        mime: "image/jpeg",
        extensions: &["jpg", "jpeg"],
        magic: b"\xff\xd8\xff",
    },
    ImageFormat {
        mime: "image/gif",
        extensions: &["gif"],
        magic: b"GIF8",
    },
    ImageFormat {
        mime: "image/webp",
        extensions: &["webp"],
        magic: b"RIFF",
    },
];

/// The image a path holds, when it holds one.
///
/// The bytes decide: a `.png` that is really text is read as text, and an image
/// without its extension is still an image. The extension only narrows a
/// format whose magic is short (`webp` shares `RIFF` with other containers).
fn image_format(path: &str, bytes: &[u8]) -> Option<&'static str> {
    let extension = std::path::Path::new(path)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map(str::to_ascii_lowercase);
    IMAGE_FORMATS
        .iter()
        .find(|format| {
            bytes.starts_with(format.magic)
                && (format.magic.len() >= 8
                    || extension
                        .as_deref()
                        .is_none_or(|ext| format.extensions.contains(&ext)))
        })
        .map(|format| format.mime)
}

/// The host's read tool.
pub(super) struct ImageReadTool {
    text: ReadTool,
    files: Arc<dyn FileSystem>,
    blobs: Arc<dyn BlobStore>,
    messages: Arc<PluginMessages>,
    capabilities: GenerationCapabilities,
    max_file_bytes: usize,
    secrets: Vec<String>,
}

impl ImageReadTool {
    pub(super) fn new(
        limits: &ReadLimits,
        files: Arc<dyn FileSystem>,
        blobs: Arc<dyn BlobStore>,
        messages: Arc<PluginMessages>,
        capabilities: GenerationCapabilities,
        max_file_bytes: u64,
        secrets: Vec<String>,
    ) -> Self {
        Self {
            text: ReadTool::new()
                .with_limits(*limits)
                .with_file_system(Arc::clone(&files)),
            files,
            blobs,
            messages,
            capabilities,
            max_file_bytes: limits
                .max_file_bytes
                .min(usize::try_from(max_file_bytes).unwrap_or(usize::MAX)),
            secrets,
        }
    }

    /// Reads an image, or fails with a message the model can act on.
    async fn image(
        &self,
        context: &ToolContext,
        path: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<ToolOutput> {
        if !self
            .capabilities
            .modalities()
            .supports_input(Modality::Image)
        {
            return Ok(ToolOutput::error(format!(
                "`{path}` is an image ({mime}) and this model cannot see images; \
                 use a model that declares image input, or read a text file instead"
            )));
        }
        let (Some(session), Some(call_id)) = (context.session, context.call_id) else {
            return Ok(ToolOutput::error(
                "an image can only be read inside a tool call with a session and a call id",
            ));
        };
        let mime = MimeType::new(mime.to_owned())
            .map_err(|error| norte::Error::InvalidInput(format!("`{mime}`: {error}")))?;
        let id = self
            .blobs
            .put(bytes)
            .await
            .map_err(|error| norte::Error::Other(error.to_string()))?;
        self.messages.enqueue_tool_message(PendingToolMessage {
            session,
            call_id,
            tool: "read".to_owned(),
            parts: vec![norte::Part::Media(MediaPart::new(
                MediaKind::Image,
                MediaSource::Blob(id),
                mime,
            ))],
        });
        Ok(ToolOutput::text(format!(
            "`{path}` is an image ({} bytes) and was attached to the conversation.",
            bytes.len()
        )))
    }

    /// The typed declaration this tool is registered from.
    pub(super) fn into_declaration(self) -> norte::ToolDeclaration<ReadRequest> {
        norte::ToolDeclaration::new(ReadTool::NAME, ReadTool::DESCRIPTION, Arc::new(self))
    }
}

#[async_trait]
impl norte::FnExecutor<ReadRequest, ToolOutput> for ImageReadTool {
    async fn call(&self, request: ReadRequest) -> Result<ToolOutput> {
        self.call_with_context(&ToolContext::new(), request).await
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        request: ReadRequest,
    ) -> Result<ToolOutput> {
        if context.is_cancelled() {
            return Err(norte::Error::Cancelled);
        }
        // FileSystem::read rejects files larger than its limit; it cannot read a
        // prefix. Classify and attach the very same bounded, confined bytes.
        let bytes = self.files.read(&request.path, self.max_file_bytes).await?;
        if context.is_cancelled() {
            return Err(norte::Error::Cancelled);
        }
        let path = request.path.to_string_lossy();
        if let Some(mime) = image_format(&path, &bytes) {
            return self.image(context, &path, mime, &bytes).await;
        }
        drop(bytes);
        // The text path is Norte's own tool, called through the trait it
        // implements on its typed surface. Its text is redacted: a file may
        // quote a key, and the model must not read one back.
        let output = norte::FnExecutor::call_with_context(&self.text, context, request).await?;
        Ok(redact(output, &self.secrets))
    }
}

/// Replaces every known secret in a tool output.
///
/// Longest first, so a short secret that is a prefix of a longer one cannot
/// leave the longer one's tail in place.
fn redact(mut output: ToolOutput, secrets: &[String]) -> ToolOutput {
    for part in &mut output.parts {
        if let norte::Part::Text(text) = part {
            *text = norte::TextPart::new(redacted(&text.text, secrets));
        }
    }
    if let Some(value) = output.structured.as_mut() {
        redact_value(value, secrets);
    }
    output
}

fn redacted(text: &str, secrets: &[String]) -> String {
    let mut clean = text.to_owned();
    let mut ordered: Vec<&String> = secrets.iter().collect();
    ordered.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    for secret in ordered {
        if !secret.is_empty() {
            clean = clean.replace(secret.as_str(), "[redacted]");
        }
    }
    clean
}

fn redact_value(value: &mut serde_json::Value, secrets: &[String]) {
    match value {
        serde_json::Value::String(text) => *text = redacted(text, secrets),
        serde_json::Value::Array(items) => {
            for item in items {
                redact_value(item, secrets);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values_mut() {
                redact_value(item, secrets);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "../../tests/unit/service/image_read.rs"]
mod tests;
