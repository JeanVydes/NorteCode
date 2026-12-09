//! Provider catalog entries and model capabilities.

use super::{Modality, ReasoningInfo};
use serde::{Deserialize, Serialize};

/// Where a provider's key comes from, as the host resolves it.
///
/// Only `File` can be removed from a client: environment variables and
/// keyring entries are not in the secrets file. `Unknown` is what an older
/// host sends, so clients stay conservative until they hear otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKeySource {
    /// The provider needs no key.
    NotNeeded,
    /// A set environment variable supplies the key.
    Environment,
    /// The 0600 secrets file supplies the key.
    File,
    /// The operating system keyring supplies the key.
    Keyring,
    /// No source currently holds a key.
    Missing,
    /// The host did not report a source.
    #[default]
    Unknown,
}

/// One provider as the editor shows it.
///
/// The wire is additive: a host may carry fields this build does not know
/// yet, and a client that refuses them is a client that crashes on upgrade
/// while the rest of the session keeps working. Unknown fields are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogProviderInfo {
    /// The provider id.
    pub provider_id: String,
    /// The display name.
    pub name: String,
    /// The base URL of its preferred wire.
    pub api: Option<String>,
    /// Whether it lives in `providers.json`. A plugin's provider does not, and
    /// editing one here would be lost on the next start.
    pub from_file: bool,
    /// Whether any of its models is in use by a session.
    pub model_count: usize,
    /// The environment variables that name this provider's key, first set and
    /// non-blank wins. A provider with none needs no key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub environment_keys: Vec<String>,
    /// Where the host found this provider's key. Defaults to `Unknown` for
    /// hosts that predate the field.
    #[serde(default)]
    pub key_source: ProviderKeySource,
}

/// One model as the editor shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogModelInfo {
    /// The provider id.
    pub provider: String,
    /// The model id.
    pub model: String,
    /// The display name.
    pub name: String,
    /// Whether it lives in `models.json`.
    pub from_file: bool,
}

/// One model the catalogue knows, flattened for a picker.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelInfo {
    /// The provider id.
    pub provider: String,
    /// The model id the provider expects.
    pub model: String,
    /// The display name.
    pub name: String,
    /// A one-line description.
    pub description: Option<String>,
    /// The context window, when known and plausible.
    pub max_context: Option<u64>,
    /// The output limit, when known and plausible.
    pub max_output: Option<u64>,
    /// Whether the model calls host functions.
    pub tools: bool,
    /// Accepted input modalities.
    pub input: Vec<Modality>,
    /// Produced output modalities.
    pub output: Vec<Modality>,
    /// The reasoning controls the host may offer.
    pub reasoning: ReasoningInfo,
    /// Whether the catalogue marks the model deprecated.
    pub deprecated: bool,
}
