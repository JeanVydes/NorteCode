//! Dynamic plugin loading for the Norte Code server.
//!
//! This is the only crate allowed to cross the dynamic-library boundary. The
//! RAEP server remains `forbid(unsafe_code)` and receives an ordinary
//! [`Plugins`] registry from this crate.

#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

mod commands;
mod context;
mod identity;
mod installer;
mod lifecycle;
mod offerings;
pub mod plugins;
mod portable;
pub use portable::ExtensionPlugin;

pub use commands::{
    CommandArgument, CommandExecutionError, CommandName, CommandOutput, CommandRegistrationError,
    CommandRegistry, CommandSpec, RegisteredCommand,
};
pub use context::RoutePolicies;
pub use context::{
    BundledInventory, PluginHostAdapter, PreparedAction, SessionAccess, SessionView, invocation,
};
pub use installer::{
    install_all_plugins, install_plugin, installed_libraries, plugin_dir, plugin_info,
    recorded_sources, remove_plugin, set_plugin_enabled, update_plugins,
};
pub use lifecycle::{
    EffectPermit, GenerationLease, PluginPublication, PluginReloadReport, ScopedModelTool,
};
pub use offerings::{PluginTools, capture, commands_for, tools_for, widgets_for};
pub use plugins::{
    PLUGIN_ABI_SYMBOL, PLUGIN_ABI_VERSION, Plugin, PluginContext, PluginInvocation, Plugins,
    WidgetDefinition,
};

static LIBRARIES: Mutex<Vec<(PathBuf, Arc<libloading::Library>)>> = Mutex::new(Vec::new());

/// The filenames of the resident native libraries, including disabled but pinned ones.
#[must_use]
pub fn loaded_files() -> Vec<String> {
    identity::files()
}

/// Whether a plugin file loaded in this process.
#[must_use]
pub fn is_loaded(file_name: &str) -> bool {
    loaded_plugin_name(file_name).is_some()
}

/// The name declared by the plugin loaded from a library file.
#[must_use]
pub fn loaded_plugin_name(file_name: &str) -> Option<String> {
    identity::declared_name(file_name)
}

/// The plugin files that failed to load in this process, with the reason.
static FAILED_FILES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// The reason a plugin file failed to load, when it did.
#[must_use]
pub fn failure_reason(file_name: &str) -> Option<String> {
    FAILED_FILES.lock().ok().and_then(|files| {
        files
            .iter()
            .find(|(known, _)| known == file_name)
            .map(|(_, reason)| reason.clone())
    })
}

/// Records a plugin file that failed to load.
fn remember_failure(path: &Path, reason: &str) {
    let Some(file) = path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    if let Ok(mut files) = FAILED_FILES.lock() {
        files.retain(|(known, _)| known != file);
        files.push((file.to_owned(), reason.to_owned()));
    }
}

/// Loads all enabled dynamic plugins from the configured plugin directory.
///
/// Invalid or incompatible libraries are reported and skipped so one broken
/// optional plugin cannot prevent the server from starting.
pub fn load_plugins(plugins: &mut Plugins, context: impl Fn(&str) -> PluginContext) {
    let plugin_dir = installer::plugin_dir();
    let Ok(entries) = std::fs::read_dir(&plugin_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|value| value.to_str()) else {
            continue;
        };
        if !matches!(ext, "so" | "dll" | "dylib") {
            continue;
        }
        let startup_hash = identity::digest(&path);
        match load_one(&path) {
            Ok(mut plugin) => {
                let name = plugin.name();
                if plugins.names().contains(&name) {
                    remember_failure(&path, "a plugin with this name is already loaded");
                    continue;
                }
                identity::remember(&path, name, startup_hash);
                let ctx = context(name);
                plugin.set_context(ctx);
                plugins.add(plugin);
            }
            Err(error) => {
                remember_failure(&path, &error);
                tracing::warn!(path = %path.display(), %error, "could not load plugin");
            }
        }
    }
}

fn load_one(path: &Path) -> Result<Box<dyn Plugin>, String> {
    let library = library(path)?;
    check_abi(&library)?;
    let create: libloading::Symbol<unsafe extern "C" fn() -> *mut dyn Plugin> =
        // SAFETY: trusted same-build plugins export this exact factory signature.
        unsafe { library.get(b"create_plugin\0") }
            .map_err(|error| format!("does not export create_plugin: {error}"))?;
    // SAFETY: the plugin factory contract transfers one Box allocation to the host.
    let raw = unsafe { create() };
    if raw.is_null() {
        return Err("create_plugin returned a null pointer".to_owned());
    }
    // SAFETY: the non-null factory result is uniquely owned; LIBRARIES retains the vtable.
    Ok(unsafe { Box::from_raw(raw) })
}

fn library(path: &Path) -> Result<Arc<libloading::Library>, String> {
    let mut libraries = LIBRARIES
        .lock()
        .map_err(|_| "the plugin registry is poisoned".to_owned())?;
    if let Some((_, library)) = libraries.iter().find(|(known, _)| known == path) {
        return Ok(Arc::clone(library));
    }
    let library = Arc::new(
        // SAFETY: loading runs native initialization; installation is a trust boundary.
        unsafe { libloading::Library::new(path) }
            .map_err(|error| format!("could not load library: {error}"))?,
    );
    libraries.push((path.to_path_buf(), Arc::clone(&library)));
    Ok(library)
}

fn check_abi(library: &libloading::Library) -> Result<(), String> {
    let version: libloading::Symbol<unsafe extern "C" fn() -> u32> =
        // SAFETY: the plugin contract reserves this symbol for the C version getter.
        unsafe { library.get(PLUGIN_ABI_SYMBOL) }
            .map_err(|error| format!("does not export norte_plugin_abi_version: {error}"))?;
    // SAFETY: the checked symbol borrows the still-loaded library.
    let theirs = unsafe { version() };
    validate_abi(theirs)
}

fn validate_abi(plugin_version: u32) -> Result<(), String> {
    if plugin_version == PLUGIN_ABI_VERSION {
        Ok(())
    } else {
        Err(format!(
            "was built against plugin interface {plugin_version}, host speaks {PLUGIN_ABI_VERSION}"
        ))
    }
}

#[cfg(test)]
#[path = "../tests/unit/abi.rs"]
mod tests;
