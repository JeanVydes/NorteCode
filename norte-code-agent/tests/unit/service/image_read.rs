use std::sync::Arc;

use norte::{
    AnyFunction as _, BlobStore, CallId, Capabilities, InMemoryBlobStore, Modality, SessionId,
    ToolContext, ToolOutput,
};
use norte_tools::ReadLimits;
use norte_tools::files::LocalFileSystem;

use super::{ImageReadTool, image_format};
use crate::service::plugin_messages::PluginMessages;

fn tool(capabilities: Capabilities, messages: Arc<PluginMessages>) -> ImageReadTool {
    tool_with_secrets(capabilities, messages, Vec::new())
}

fn tool_with_secrets(
    capabilities: Capabilities,
    messages: Arc<PluginMessages>,
    secrets: Vec<String>,
) -> ImageReadTool {
    ImageReadTool::new(
        &ReadLimits::default(),
        Arc::new(LocalFileSystem),
        Arc::new(InMemoryBlobStore::new()) as Arc<dyn BlobStore>,
        messages,
        capabilities,
        1024 * 1024,
        secrets,
    )
}

fn context(session: SessionId, call: CallId) -> ToolContext {
    let mut context = ToolContext::new();
    context.session = Some(session);
    context.call_id = Some(call);
    context
}

fn scratch(name: &str, bytes: &[u8]) -> String {
    let directory =
        std::env::temp_dir().join(format!("norte-image-read-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("directory");
    let path = directory.join(name);
    std::fs::write(&path, bytes).expect("write");
    path.to_string_lossy().into_owned()
}

#[test]
fn the_bytes_decide_whether_a_file_is_an_image() {
    assert_eq!(
        image_format("a.png", b"\x89PNG\r\n\x1a\nrest"),
        Some("image/png")
    );
    assert_eq!(
        image_format("a.jpg", b"\xff\xd8\xffrest"),
        Some("image/jpeg")
    );
    assert_eq!(image_format("noext", b"GIF89a"), Some("image/gif"));
    // A RIFF container that is not webp stays text.
    assert_eq!(image_format("a.wav", b"RIFF....WAVE"), None);
    assert_eq!(image_format("a.webp", b"RIFF....WEBP"), Some("image/webp"));
    // An image extension over text is text.
    assert_eq!(image_format("a.png", b"plain text"), None);
}

#[tokio::test]
async fn an_image_becomes_a_tool_message_when_the_model_sees_images() {
    let messages = Arc::new(PluginMessages::default());
    let tool = tool(
        Capabilities::builder()
            .input(Modality::Text)
            .input(Modality::Image)
            .build(),
        Arc::clone(&messages),
    );
    let session = SessionId::new();
    let call = CallId::new();
    let path = scratch("ok.png", b"\x89PNG\r\n\x1a\npayload");
    let output = tool
        .execute(
            &context(session, call),
            &serde_json::json!({ "path": path }),
        )
        .await
        .expect("read");
    assert!(!output.is_error, "{}", output.is_error);
    let waiting = messages.take(session);
    assert_eq!(waiting.tool_messages.len(), 1);
    let pending = &waiting.tool_messages[0];
    assert_eq!(pending.tool, "read");
    assert_eq!(pending.call_id, call);
    assert!(matches!(pending.parts[0], norte::Part::Media(_)));
}

#[tokio::test]
async fn an_image_fails_when_the_model_cannot_see_it() {
    let messages = Arc::new(PluginMessages::default());
    let tool = tool(
        Capabilities::builder().input(Modality::Text).build(),
        Arc::clone(&messages),
    );
    let session = SessionId::new();
    let path = scratch("blind.png", b"\x89PNG\r\n\x1a\npayload");
    let output: ToolOutput = tool
        .execute(
            &context(session, CallId::new()),
            &serde_json::json!({ "path": path }),
        )
        .await
        .expect("read");
    assert!(output.is_error);
    assert!(messages.take(session).tool_messages.is_empty());
}

#[tokio::test]
async fn a_text_file_still_reads_as_text() {
    let messages = Arc::new(PluginMessages::default());
    let tool = tool(
        Capabilities::builder().input(Modality::Text).build(),
        messages,
    );
    let path = scratch("notes.txt", b"line one\nline two\n");
    let output = tool
        .execute(&ToolContext::new(), &serde_json::json!({ "path": path }))
        .await
        .expect("read");
    assert!(!output.is_error);
    let text = output
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .map(std::borrow::ToOwned::to_owned)
        .collect::<String>();
    assert!(text.contains("line one"), "{text}");
}

#[tokio::test]
async fn a_key_in_a_file_comes_back_redacted() {
    let messages = Arc::new(PluginMessages::default());
    let tool = tool_with_secrets(
        Capabilities::builder().input(Modality::Text).build(),
        messages,
        vec!["sk-live-123".to_owned()],
    );
    let path = scratch("env.txt", b"API_KEY=sk-live-123\n");
    let output = tool
        .execute(&ToolContext::new(), &serde_json::json!({ "path": path }))
        .await
        .expect("read");
    let text = output
        .parts
        .iter()
        .filter_map(norte::Part::as_text)
        .map(std::borrow::ToOwned::to_owned)
        .collect::<String>();
    assert!(!text.contains("sk-live-123"), "{text}");
    assert!(text.contains("[redacted]"), "{text}");
}
