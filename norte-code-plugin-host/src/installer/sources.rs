//! Serialized registry mutations and atomic plugin provenance snapshots.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where an installed plugin came from.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct PluginSource {
    pub(super) url: String,
    pub(super) package: Option<String>,
}

/// A fail-closed cross-process writer guard. A crashed writer leaves a lock
/// directory for an operator to inspect rather than letting an update race.
pub(super) struct RegistryWrite(PathBuf);

impl RegistryWrite {
    pub(super) fn acquire(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create plugin directory: {e}"))?;
        let path = dir.join(".registry-write-lock");
        std::fs::create_dir(&path)
            .map_err(|e| format!("cannot acquire registry lock at {}: {e}", path.display()))?;
        Ok(Self(path))
    }

    /// Publish the source record before switching a library's directory entry.
    /// If the switch fails, restore the prior record while still holding the
    /// exclusive registry lock. A crash between the two renames leaves the
    /// lock present; this is not a multi-file crash-atomic transaction.
    pub(super) fn publish(
        &self,
        stem: &str,
        source: Option<PluginSource>,
        switch: impl FnOnce() -> std::io::Result<()>,
    ) -> Result<(), String> {
        let dir = self.0.parent().ok_or("registry lock has no directory")?;
        let mut sources = load_sources(dir)?;
        let previous = match source {
            Some(source) => sources.insert(stem.to_owned(), source),
            None => sources.remove(stem),
        };
        save_sources(dir, &sources)?;
        if let Err(error) = switch() {
            match previous {
                Some(record) => {
                    sources.insert(stem.to_owned(), record);
                }
                None => {
                    sources.remove(stem);
                }
            }
            save_sources(dir, &sources).map_err(|rollback| format!("could not publish {stem}: {error}; could not restore its source record: {rollback}"))?;
            return Err(format!("could not publish {stem}: {error}"));
        }
        Ok(())
    }
}

impl Drop for RegistryWrite {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir(&self.0) {
            tracing::warn!(%error, "could not release the plugin registry lock");
        }
    }
}

pub(super) fn load_sources(dir: &Path) -> Result<BTreeMap<String, PluginSource>, String> {
    match std::fs::read_to_string(dir.join("sources.json")) {
        Ok(text) => parse_sources(&text)
            .ok_or_else(|| "invalid plugin sources.json; refusing to overwrite it".to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(format!("could not read plugin sources: {error}")),
    }
}

pub(super) fn parse_sources(text: &str) -> Option<BTreeMap<String, PluginSource>> {
    let stored: serde_json::Value = serde_json::from_str(text).ok()?;
    let stored = stored.as_object()?;
    stored
        .iter()
        .map(|(stem, source)| {
            // Older sidecars stored the bare URL instead of an object.
            let source = match source {
                serde_json::Value::String(url) => PluginSource {
                    url: url.clone(),
                    package: None,
                },
                stored => serde_json::from_value(stored.clone()).ok()?,
            };
            Some((stem.clone(), source))
        })
        .collect()
}

fn save_sources(dir: &Path, sources: &BTreeMap<String, PluginSource>) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(sources).map_err(|e| e.to_string())?;
    let staged = dir.join(format!(".{}.json.new", uuid::Uuid::new_v4()));
    if let Err(error) = std::fs::write(&staged, bytes)
        .and_then(|()| std::fs::rename(&staged, dir.join("sources.json")))
    {
        let _ = std::fs::remove_file(staged);
        return Err(format!("could not publish plugin sources: {error}"));
    }
    Ok(())
}
