//! Provider keys: where a host finds one and where a typed one is saved.
//!
//! The catalogue names the environment variables a provider accepts
//! (`environment_keys`). A host may install a [`KeyStore`] on the
//! [`Config`](crate::config::Config) to add the OS keyring and the 0600
//! `secrets.json` fallback; without one, only the environment is read.
//!
//! The file is a flat object keyed by provider id:
//!
//! ```json
//! { "ollamacloud": "sk-..." }
//! ```
//!
//! It is written atomically with mode 0600, and never holds a project key: the
//! path is always the user's configuration directory.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use norte_code_wire::ProviderKeySource;

use crate::config::{ApiKey, ConfigError, atomic_write_with, user_config_path};

/// Where a typed key was stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStorage {
    /// The OS keyring.
    Keyring,
    /// The 0600 `secrets.json` file.
    File,
}

/// A failure while saving a key.
#[derive(Clone, Debug, thiserror::Error)]
pub enum KeyStoreError {
    /// This host has no store that can persist a key.
    #[error("this host has no key store")]
    Unsupported,
    /// The value to save was empty.
    #[error("the key is empty")]
    Empty,
    /// The OS keyring refused the key.
    #[error("the OS keyring refused the key: {0}")]
    Keyring(String),
    /// The 0600 file could not be written.
    #[error("could not write the key file: {0}")]
    File(String),
    /// Neither store accepted the key.
    #[error(
        "the OS keyring refused the key ({keyring}) and the key file could not be written ({file})"
    )]
    Both {
        /// Why the keyring failed.
        keyring: String,
        /// Why the file failed.
        file: String,
    },
}

/// A host's provider-key source.
///
/// [`resolve`](Self::resolve) is the chain a request uses: environment, the
/// host's cache, the OS keyring and the 0600 file. [`known`](Self::known) is
/// the subset available without asking the OS store, for redaction.
pub trait KeyStore: Send + Sync + fmt::Debug {
    /// Resolves a provider's key, or explains why none was found.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Secret`] when no source holds a key.
    fn resolve(&self, provider: &str, environment_keys: &[String]) -> Result<ApiKey, ConfigError>;

    /// The key already known without querying the OS keyring.
    ///
    /// This is what a redaction pass uses: a provider whose key sits in the OS
    /// keyring but was never used this run does not unlock it. An empty
    /// `environment_keys` list returns the empty key a local endpoint uses.
    fn known(&self, provider: &str, environment_keys: &[String]) -> Option<ApiKey>;

    /// Where this provider's key currently comes from.
    fn source(&self, provider: &str, environment_keys: &[String]) -> ProviderKeySource;

    /// Saves a key the person typed.
    ///
    /// # Errors
    ///
    /// Returns [`KeyStoreError`] when neither the OS keyring nor the 0600 file
    /// accepted it.
    fn save(&self, provider: &str, key: &str) -> Result<KeyStorage, KeyStoreError>;

    /// Removes a key the person no longer wants stored.
    ///
    /// A missing entry is not an error: there is nothing to remove. The
    /// environment is not touched — a variable set in the shell stays set.
    ///
    /// # Errors
    ///
    /// Returns [`KeyStoreError`] when neither store could be updated.
    fn delete(&self, provider: &str) -> Result<(), KeyStoreError>;
}

/// The key in the catalogue's environment variables, or `None`.
///
/// The first variable that is set and whose value is not blank wins.
#[must_use]
pub fn environment_value(environment_keys: &[String]) -> Option<ApiKey> {
    for name in environment_keys {
        if let Ok(value) = std::env::var(name) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(ApiKey::new(value.to_owned()));
            }
        }
    }
    None
}

/// The environment key, or the error a provider with no key reports.
///
/// A provider that names no variable needs no credential: that is a local
/// endpoint, and it resolves to an empty key.
///
/// # Errors
///
/// Returns [`ConfigError::Secret`] when the provider names variables and none
/// of them holds a value.
pub fn environment_key(provider: &str, environment_keys: &[String]) -> Result<ApiKey, ConfigError> {
    if environment_keys.is_empty() {
        return Ok(ApiKey::new(String::new()));
    }
    if let Some(key) = environment_value(environment_keys) {
        return Ok(key);
    }
    Err(ConfigError::Secret {
        provider: provider.to_owned(),
        message: format!("no value in any of: {}", environment_keys.join(", ")),
    })
}

/// The user-level `secrets.json`, beside `service.json`.
#[must_use]
pub fn secrets_path() -> Option<PathBuf> {
    user_config_path().map(|path| path.with_file_name("secrets.json"))
}

/// The key stored in `path` for `provider`, when there is one.
///
/// A missing or malformed file reads as no keys; the file is a cache of typed
/// keys, not a configuration that should stop a run.
#[must_use]
pub fn read_secret(path: &Path, provider: &str) -> Option<ApiKey> {
    let value = read_secrets(path).remove(provider)?;
    let value = value.trim();
    (!value.is_empty()).then(|| ApiKey::new(value.to_owned()))
}

/// Stores `key` under `provider`, preserving the other entries.
///
/// The file is written atomically and always ends with mode 0600, even when it
/// already existed with broader permissions.
///
/// # Errors
///
/// Returns [`KeyStoreError::File`] when the file cannot be read, serialized or
/// written.
pub fn save_secret(path: &Path, provider: &str, key: &str) -> Result<(), KeyStoreError> {
    let mut secrets = read_secrets(path);
    secrets.insert(provider.to_owned(), key.to_owned());
    let body = serde_json::to_vec_pretty(&secrets)
        .map_err(|error| KeyStoreError::File(error.to_string()))?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|error| KeyStoreError::File(format!("{}: {error}", parent.display())))?;
    }
    atomic_write_with(path, &body, true).map_err(|error| KeyStoreError::File(error.to_string()))
}

/// Removes `provider` from the 0600 file, preserving the other entries.
///
/// A missing file or a missing entry is not an error: there is nothing to
/// remove. When no entries remain the file is removed, so an empty
/// `secrets.json` never lingers.
///
/// # Errors
///
/// Returns [`KeyStoreError::File`] when the file cannot be read, serialized or
/// written.
pub fn delete_secret(path: &Path, provider: &str) -> Result<(), KeyStoreError> {
    let mut secrets = read_secrets(path);
    if secrets.remove(provider).is_none() {
        // Nothing to do: the entry was never there.
        return Ok(());
    }
    if secrets.is_empty() {
        // Drop the file rather than leaving an empty object behind.
        if path.exists() {
            fs::remove_file(path).map_err(|error| KeyStoreError::File(error.to_string()))?;
        }
        Ok(())
    } else {
        let body = serde_json::to_vec_pretty(&secrets)
            .map_err(|error| KeyStoreError::File(error.to_string()))?;
        atomic_write_with(path, &body, true).map_err(|error| KeyStoreError::File(error.to_string()))
    }
}

fn read_secrets(path: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// A key store backed by the 0600 `secrets.json` beside the config.
///
/// The environment is tried first — `environment_keys`, first set and
/// non-blank wins — and the file is the fallback. This is the store a host
/// installs when it has no OS keyring (or before it talks to one): the file
/// is the key the catalogue promised to check, and the rest of the chain
/// behaves exactly as if the environment held the key itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct FileKeyStore;

impl KeyStore for FileKeyStore {
    fn resolve(&self, provider: &str, environment_keys: &[String]) -> Result<ApiKey, ConfigError> {
        if environment_keys.is_empty() {
            return Ok(ApiKey::new(String::new()));
        }
        if let Some(key) = environment_value(environment_keys) {
            return Ok(key);
        }
        if let Some(key) = self.known(provider, environment_keys) {
            return Ok(key);
        }
        Err(ConfigError::Secret {
            provider: provider.to_owned(),
            message: format!(
                "no value in {} and none in secrets.json",
                environment_keys.join(", ")
            ),
        })
    }

    fn known(&self, provider: &str, environment_keys: &[String]) -> Option<ApiKey> {
        if environment_keys.is_empty() {
            return Some(ApiKey::new(String::new()));
        }
        if let Some(key) = environment_value(environment_keys) {
            return Some(key);
        }
        let path = secrets_path()?;
        read_secret(&path, provider)
    }

    fn source(&self, provider: &str, environment_keys: &[String]) -> ProviderKeySource {
        if environment_keys.is_empty() {
            return ProviderKeySource::NotNeeded;
        }
        if environment_value(environment_keys).is_some() {
            return ProviderKeySource::Environment;
        }
        match secrets_path().and_then(|path| read_secret(&path, provider)) {
            Some(_) => ProviderKeySource::File,
            None => ProviderKeySource::Missing,
        }
    }

    fn save(&self, provider: &str, key: &str) -> Result<KeyStorage, KeyStoreError> {
        if key.trim().is_empty() {
            return Err(KeyStoreError::Empty);
        }
        let path = secrets_path().ok_or(KeyStoreError::Unsupported)?;
        save_secret(&path, provider, key).map(|()| KeyStorage::File)
    }

    fn delete(&self, provider: &str) -> Result<(), KeyStoreError> {
        let path = secrets_path().ok_or(KeyStoreError::Unsupported)?;
        delete_secret(&path, provider)
    }
}

#[cfg(test)]
#[path = "../tests/unit/keys.rs"]
mod tests;
