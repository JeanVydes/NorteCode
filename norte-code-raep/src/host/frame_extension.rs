//! The `norte_code` namespace of a frame's extension data.

use serde_json::Value;

/// The key the extension namespace lives under.
const NAMESPACE: &str = "norte_code";
/// The key the client id lives under.
const CLIENT_ID: &str = "client_id";

/// The `norte_code` extension of one frame.
///
/// The extension itself is open by RAEP's design, so it stays a JSON value at
/// the boundary; this is the one place that knows which keys inside it are
/// ours, instead of every caller spelling them.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameExtension<'a> {
    value: Option<&'a Value>,
}

impl<'a> FrameExtension<'a> {
    /// The extension of one frame, which may be absent.
    #[must_use]
    pub fn of(ext: Option<&'a Value>) -> Self {
        Self { value: ext }
    }

    /// The client id this frame claims, when it has a usable one.
    #[must_use]
    pub fn client_id(&self) -> Option<&'a str> {
        self.value?
            .get(NAMESPACE)?
            .get(CLIENT_ID)?
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 128)
    }

    /// Sets the client id, keeping whatever else the extension holds.
    ///
    /// A frame with no extension, or with one that is not an object, gets a
    /// fresh namespace: the id is always written where a reader looks for it.
    pub fn set_client_id(ext: &mut Option<Value>, client_id: &str) {
        let root = ext.get_or_insert_with(object);
        if !root.is_object() {
            *root = object();
        }
        let Some(root) = root.as_object_mut() else {
            return;
        };
        let namespace = root.entry(NAMESPACE).or_insert_with(object);
        if !namespace.is_object() {
            *namespace = object();
        }
        if let Some(namespace) = namespace.as_object_mut() {
            namespace.insert(CLIENT_ID.to_owned(), Value::String(client_id.to_owned()));
        }
    }
}

/// An empty JSON object.
fn object() -> Value {
    Value::Object(serde_json::Map::default())
}
