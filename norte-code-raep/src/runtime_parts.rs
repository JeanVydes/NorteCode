//! What the runtime is built from, as one value.
//!
//! The runtime needs a service's inputs and its profiles together; passing
//! them one by one made every caller repeat the list and every addition a
//! change in every call site.

use std::sync::Arc;

use norte_code_config::Agent;
use norte_code_core::catalog::Catalog;
use norte_code_core::directory::DirectoryBackend;
use norte_code_plugin_host::PluginTools;
use norte_code_wire::catalog::{Models, Providers};

/// The plugin catalogue's two halves.
#[derive(Clone, Debug, Default)]
pub struct PluginCatalogue {
    /// Providers the loaded plugins offer.
    pub providers: Providers,
    /// Models the loaded plugins offer.
    pub models: Models,
}

/// The runtime's inputs: the service's dependencies and the profiles.
pub struct RuntimeParts<'a> {
    /// The canonical workspace captured before loading the configuration.
    pub workspace: std::path::PathBuf,
    /// The host's model construction and observation policy.
    pub factory: Arc<dyn norte_code_agent::ModelFactory>,
    /// The default agent: its configuration is the service's own.
    pub default_agent: Agent,
    /// Every profile, the default included.
    pub profiles: Vec<Agent>,
    /// Host and workspace ceilings from their verified configuration sources.
    pub tool_policy: norte_code_config::ScopedToolPolicy,
    /// The catalogue the sessions resolve models against.
    pub catalog: Arc<Catalog>,
    /// The conversation graph's store.
    pub store: Arc<dyn norte_code_core::Store>,
    /// The bytes a media part is stored in.
    pub blobs: Arc<dyn norte::BlobStore>,
    /// The session records' durable home.
    pub directory: Arc<dyn DirectoryBackend>,
    /// The catalogue the loaded plugins contribute.
    pub plugin_catalogue: &'a PluginCatalogue,
    /// The tools the loaded plugins contribute.
    pub plugin_tools: &'a PluginTools,
    /// How many inputs may wait for a turn.
    pub max_queued_inputs: usize,
}

pub(super) fn allowed_origins() -> Vec<String> {
    std::env::var("NORTE_CODE_ALLOWED_ORIGINS").map_or_else(
        |_| super::HostConfig::default().allowed_origins,
        |origins| {
            origins
                .split(',')
                .map(str::trim)
                .filter(|origin| !origin.is_empty())
                .map(str::to_owned)
                .collect()
        },
    )
}

/// Bind every accepted token to exactly one principal. Do not fall back to
/// anonymous access on a missing, malformed or partially decoded configuration.
pub(super) fn auth_principals() -> Result<std::collections::HashMap<String, String>, &'static str> {
    let mut principals = std::collections::HashMap::new();
    let invalid = "invalid RAEP authentication configuration";
    if let Some(value) = std::env::var_os("NORTE_CODE_AUTH_USERS") {
        for entry in value.to_str().ok_or(invalid)?.split(',') {
            let (token, subject) = entry.split_once('=').ok_or(invalid)?;
            if !crate::local::valid_bearer(token)
                || subject.trim() != subject
                || subject.is_empty()
                || subject.chars().any(char::is_control)
                || subject == "anonymous"
                || raep_types_v2::SubjectId::new(subject).is_err()
                || principals
                    .insert(token.to_owned(), subject.to_owned())
                    .is_some()
            {
                return Err(invalid);
            }
        }
    }
    if let Some(value) = std::env::var_os("NORTE_CODE_AUTH_TOKEN") {
        let token = value.into_string().map_err(|_| invalid)?;
        if !crate::local::valid_bearer(&token) {
            return Err(invalid);
        }
        principals.entry(token).or_insert_with(|| "default".into());
    }
    if principals.is_empty() {
        return Err("a named RAEP credential is required");
    }
    Ok(principals)
}

/// Wires the 0600 `secrets.json` into every agent's config so a key the
/// client writes there is usable on the host.
pub(super) fn install_file_key_store(agents: Vec<Agent>) -> Vec<Agent> {
    agents
        .into_iter()
        .map(|mut agent| {
            agent.keys = Some(Arc::new(norte_code_config::keys::FileKeyStore));
            agent
        })
        .collect()
}
