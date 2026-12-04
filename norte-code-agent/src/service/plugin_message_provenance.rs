use norte::domain::message::Message;
use norte::domain::part::{ExtensionPart, Part};
use norte_code_wire::{MessageOrigin, PluginId};

/// The one namespace every host-injected message carries its origin in.
///
/// A plugin message, a job report, a child's question and a plain user message
/// all arrive as user messages, and the role cannot tell them apart. The origin
/// is one extension part with this namespace, so a reader has one place to
/// look and a new origin is one enum variant, not another mechanism.
pub(super) const NAMESPACE: &str = "norte-code/message-origin";

/// The origin part for `origin`.
pub(super) fn part(origin: &MessageOrigin) -> Option<Part> {
    let data = serde_json::to_value(origin).ok()?;
    Some(Part::Extension(ExtensionPart {
        namespace: NAMESPACE.to_owned(),
        data,
    }))
}

/// The origin recorded in a message, when it carries one.
pub(super) fn from_message(message: &Message) -> Option<MessageOrigin> {
    from_parts(&message.parts)
}

/// The origin recorded in a list of parts, when one carries it.
pub(super) fn from_parts(parts: &[Part]) -> Option<MessageOrigin> {
    parts.iter().find_map(|part| match part {
        Part::Extension(extension) if extension.namespace == NAMESPACE => {
            serde_json::from_value(extension.data.clone()).ok()
        }
        _ => None,
    })
}

/// The plugin a message came from, when it came from one.
pub(super) fn plugin_of(origin: &MessageOrigin) -> Option<(&PluginId, &str)> {
    match origin {
        MessageOrigin::Plugin { plugin_id, call_id } => Some((plugin_id, call_id)),
        _ => None,
    }
}
