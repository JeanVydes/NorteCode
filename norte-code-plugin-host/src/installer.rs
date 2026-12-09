//! Plugin management: install, list, and remove plugins from
//! ~/.config/norte-code/plugins/.
//!
//! Installing a plugin clones a git repository, builds it as a cdylib, and
//! copies the resulting shared library into the plugin directory.
//! This requires `cargo` and `git` to be available on the system.
//!
//! The clone and the build are run with their output captured rather than
//! printed: the terminal belongs to the client, and a build log is a page of
//! somebody else's warnings that the person who asked to install a plugin did
//! not come to read. What the build said when it *failed* is kept, because
//! that is the one thing worth reading.

use std::path::{Path, PathBuf};
use std::process::Command;

/// How many lines of a failed build are kept for the error.
///
/// Enough to say what went wrong and not enough to bury the message: the
/// lines that matter are the last ones, and everything before them is a
/// dependency's warning about a dependency.
const BUILD_ERROR_LINES: usize = 6;

/// The directory where plugin libraries live.
///
/// `NORTE_CODE_PLUGINS` wins when set; otherwise `$HOME/.config/norte-code/plugins`.
#[must_use]
pub fn plugin_dir() -> PathBuf {
    if let Ok(value) = std::env::var("NORTE_CODE_PLUGINS") {
        return PathBuf::from(value);
    }
    let home = std::env::var("HOME").unwrap_or_default();
    if home.is_empty() {
        return PathBuf::new();
    }
    PathBuf::from(home).join(".config/norte-code/plugins")
}

mod sources;

#[cfg(test)]
use sources::parse_sources;
use sources::{PluginSource, RegistryWrite, load_sources};

/// List installed plugins. Each .so file in the plugin directory is a plugin;
/// its file name (without extension) is the plugin name.
#[cfg(test)]
pub(crate) fn list_plugins() -> Vec<String> {
    installed_libraries()
        .into_iter()
        .filter_map(|path| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_owned)
        })
        .collect()
}

/// The plugin libraries installed, in the order the directory holds them.
///
/// The paths and not the names: a name is what the file is called, and what a
/// command needs is the file — to load it, or to say what it is called.
#[must_use]
pub fn installed_libraries() -> Vec<PathBuf> {
    installed_entries()
        .into_iter()
        .filter(|path| is_library(path))
        .collect()
}

/// Remove an installed plugin by name.
///
/// The name is the library stem shown in the installed list, whether the
/// plugin is enabled or disabled.
///
/// # Errors
///
/// Returns an error when the plugin is not installed or the file cannot be removed.
pub fn remove_plugin(name: &str) -> Result<(), String> {
    let dir = plugin_dir();
    let write = RegistryWrite::acquire(&dir)?;
    let path = library_named(name).ok_or_else(|| format!("plugin {name} not found"))?;
    write.publish(name, None, || std::fs::remove_file(&path))
}

/// The library a plugin is known by.
///
/// Lists and operations identify both enabled and disabled entries by their original library stem.
pub(crate) fn library_named(name: &str) -> Option<PathBuf> {
    installed_entries()
        .into_iter()
        .find(|path| library_stem(path) == Some(name))
}

fn library_stem(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    Path::new(name.strip_suffix(DISABLED_SUFFIX).unwrap_or(name))
        .file_stem()?
        .to_str()
}

/// Install one plugin package from a git URL.
///
/// Clones the repository into a temporary directory, builds it as a cdylib, and
/// copies the resulting shared library into the plugin directory. Returns the
/// name of the library that was installed.
///
/// The clone never asks for credentials: a build that stops to ask is a build
/// a person cannot get out of, and the answer to a private repository is to
/// use one that can be read. The build installs one package; a workspace with
/// several plugin packages reports which ones exist — pass one with
/// `package` or use [`install_all_plugins`].
///
/// `on_progress` is called with the step number, the total step count and a
/// short label, so a caller can show where the install stands.
///
/// # Errors
///
/// Returns an error when the repository has no plugin package, the named package
/// does not exist, or the build fails. The failed build's last lines are kept.
pub fn install_plugin(
    url: &str,
    package: Option<&str>,
    on_progress: &dyn Fn(usize, usize, &str),
) -> Result<String, String> {
    let tmp_dir = std::env::temp_dir().join(format!(
        "norte-code-plugin-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let installed = build_plugin_inner(url, package, &tmp_dir, on_progress);
    // The temporary directory goes either way: a failed build leaves a
    // directory with a whole `target/` in it, and nobody asked for that.
    let _ = std::fs::remove_dir_all(&tmp_dir);
    installed
}

/// Installs every plugin package in a workspace, one after another.
///
/// Each package is built and installed on its own, and its outcome is
/// reported, so one failure does not stop the rest. Returns the installed
/// library stems, or an error when the workspace holds no plugin package.
///
/// # Errors
///
/// Returns an error describing any failed packages and successful installations.
pub fn install_all_plugins(
    url: &str,
    on_progress: &dyn Fn(usize, usize, &str),
) -> Result<Vec<String>, String> {
    let tmp_dir = std::env::temp_dir().join(format!(
        "norte-code-plugin-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let installed = build_all_plugins(url, &tmp_dir, on_progress);
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let results = installed?;
    let mut stems = Vec::new();
    let mut errors = Vec::new();
    for (package, result) in results {
        match result {
            Ok(stem) => {
                stems.push(stem);
            }
            Err(error) => {
                errors.push(format!("{package}: {error}"));
            }
        }
    }
    if !errors.is_empty() {
        let installed = if stems.is_empty() {
            "none".to_owned()
        } else {
            stems.join(", ")
        };
        return Err(format!(
            "installed: {installed}; failed: {}",
            errors.join("; ")
        ));
    }
    Ok(stems)
}

/// Rebuilds installed plugins from the repositories they came from.
///
/// With `only`, just the plugin whose library stem matches; without
/// it, every plugin with a recorded source. Each plugin is rebuilt on its own
/// and its outcome is reported, so one failure does not stop the rest.
///
/// # Errors
///
/// Returns an error when nothing can be updated: no recorded sources, or a
/// named plugin that is not installed.
#[allow(clippy::type_complexity)]
pub fn update_plugins(only: Option<&str>) -> Result<Vec<(String, Result<String, String>)>, String> {
    let sources = load_sources(&plugin_dir())?;
    if sources.is_empty() {
        return Err(
            "no plugin has a recorded source; reinstall one with /plugins add <url>".to_owned(),
        );
    }
    let target = match only {
        Some(name) => {
            let path = library_named(name).ok_or_else(|| format!("plugin {name} not found"))?;
            Some(
                library_stem(&path)
                    .map(str::to_owned)
                    .ok_or_else(|| format!("plugin {name} not found"))?,
            )
        }
        None => None,
    };
    let mut results = Vec::new();
    for (stem, source) in sources {
        if target.as_deref().is_some_and(|target| target != stem) {
            continue;
        }
        let result = install_plugin(&source.url, source.package.as_deref(), &|_, _, _| {});
        results.push((stem, result));
    }
    if results.is_empty() {
        return Err(
            "the plugin has no recorded source; reinstall it with /plugins add <url>".to_owned(),
        );
    }
    Ok(results)
}

/// One workspace package with one plugin cdylib target.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PluginPackage {
    id: String,
    name: String,
    targets: Vec<String>,
}

/// Clone, inspect, build and install every plugin package in a workspace.
///
/// The repository is cloned and inspected once; each package is then built
/// and installed on its own, so one failure does not stop the rest.
/// `on_progress` receives the package index, the package count and the
/// package name, once per package.
///
/// # Errors
///
/// Returns an error when the workspace has no plugin package.
#[allow(clippy::type_complexity)]
fn build_all_plugins(
    url: &str,
    tmp_dir: &Path,
    on_progress: &dyn Fn(usize, usize, &str),
) -> Result<Vec<(String, Result<String, String>)>, String> {
    let packages = checkout_packages(url, tmp_dir)?;
    if packages.is_empty() {
        return Err(
            "the repository has no cdylib plugin package; a plugin must expose a cdylib target"
                .to_owned(),
        );
    }
    let total = packages.len();
    let mut results = Vec::new();
    for (index, package) in packages.iter().enumerate() {
        on_progress(index.saturating_add(1), total, &package.name);
        let result = build_and_install_package(tmp_dir, package, url);
        results.push((package.name.clone(), result));
    }
    Ok(results)
}

/// Builds one already-inspected package and installs its library.
fn build_and_install_package(
    tmp_dir: &Path,
    package: &PluginPackage,
    url: &str,
) -> Result<String, String> {
    let build = Command::new("cargo")
        .args([
            "build",
            "--release",
            "--message-format=json",
            "--package",
            &package.name,
        ])
        .current_dir(tmp_dir)
        .output()
        .map_err(|e| format!("could not run cargo: {e}"))?;
    if !build.status.success() {
        return Err(format!(
            "cargo build failed: {}",
            tail(&build.stderr, BUILD_ERROR_LINES)
        ));
    }
    let library = cdylib(&build.stdout, &package.id).ok_or_else(|| {
        format!(
            "package '{}' built no cdylib plugin; check its workspace target",
            package.name
        )
    })?;
    install_library(
        &plugin_dir(),
        &library,
        PluginSource {
            url: url.to_owned(),
            package: Some(package.name.clone()),
        },
    )
}

/// Copies a built library into the plugin directory, atomically.
///
/// Write beside the destination and rename over it. Copying in place
/// truncates the file the process may still have mapped — the update path
/// resolves a plugin by name, which loads it to read its name — and a
/// shared library rewritten under its own mapping crashes on unload. A
/// rename swaps the directory entry and leaves the old mapping intact.
fn install_library(dir: &Path, library: &Path, source: PluginSource) -> Result<String, String> {
    let write = RegistryWrite::acquire(dir)?;
    let file = library
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("the built library has no name")?;
    let stem = library_stem(library).ok_or("the built library has no stem")?;
    let enabled = dir.join(file);
    let disabled = dir.join(format!("{file}{DISABLED_SUFFIX}"));
    let dest = if disabled.try_exists().map_err(|e| e.to_string())? {
        if enabled.try_exists().map_err(|e| e.to_string())? {
            return Err(format!("both enabled and disabled copies of {stem} exist"));
        }
        disabled
    } else {
        enabled
    };
    let staging = dir.join(format!(".{}.new", uuid::Uuid::new_v4()));
    let result = std::fs::copy(library, &staging)
        .map_err(|error| format!("could not stage {stem}: {error}"))
        .and_then(|_| write.publish(stem, Some(source), || std::fs::rename(&staging, &dest)));
    if result.is_err() {
        let _ = std::fs::remove_file(staging);
    }
    result?;
    Ok(stem.to_owned())
}

/// Clone, inspect, build and install one workspace plugin.
///
/// `on_progress` receives the step number, the total step count and a short
/// label, so a caller can show where the install stands.
///
/// # Errors
///
/// Returns an error when git or cargo is missing, the clone or build fails,
/// or the package cannot be selected or installed.
fn build_plugin_inner(
    url: &str,
    selected_package: Option<&str>,
    tmp_dir: &Path,
    on_progress: &dyn Fn(usize, usize, &str),
) -> Result<String, String> {
    on_progress(1, 4, "cloning");
    let packages = checkout_packages(url, tmp_dir)?;
    on_progress(2, 4, "selecting the workspace package");
    let package = select_plugin_package(&packages, selected_package)?;
    on_progress(3, 4, &format!("building {}", package.name));
    let stem = build_and_install_package(tmp_dir, &package, url)?;
    on_progress(4, 4, "installing");
    Ok(stem)
}

/// Clones without credential prompts and inspects the workspace once.
fn checkout_packages(url: &str, tmp_dir: &Path) -> Result<Vec<PluginPackage>, String> {
    let clone = Command::new("git")
        .args(["clone", "--depth", "1", "--", url])
        .arg(tmp_dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "/bin/true")
        .env("SSH_ASKPASS", "/bin/true")
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if !clone.status.success() {
        return Err(format!(
            "git clone failed: {}",
            tail(&clone.stderr, BUILD_ERROR_LINES)
        ));
    }
    let metadata = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(tmp_dir)
        .output()
        .map_err(|error| format!("could not inspect the workspace with cargo: {error}"))?;
    if !metadata.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            tail(&metadata.stderr, BUILD_ERROR_LINES)
        ));
    }
    plugin_packages(&metadata.stdout)
}

/// The `cargo metadata` fields this host reads.
///
/// Cargo's output is a vendor document, so only what is used is declared and
/// every other field is ignored.
#[derive(serde::Deserialize)]
struct CargoMetadata {
    packages: Vec<CargoPackage>,
}

#[derive(serde::Deserialize)]
struct CargoPackage {
    id: String,
    name: String,
    #[serde(default)]
    targets: Vec<CargoTarget>,
}

#[derive(serde::Deserialize)]
struct CargoTarget {
    name: String,
    #[serde(default)]
    crate_types: Vec<String>,
}

/// One `compiler-artifact` line of `cargo build --message-format json`.
#[derive(serde::Deserialize)]
struct CargoArtifact {
    reason: String,
    #[serde(default)]
    package_id: Option<String>,
    #[serde(default)]
    target: Option<CargoArtifactTarget>,
    #[serde(default)]
    filenames: Vec<String>,
}

#[derive(serde::Deserialize)]
struct CargoArtifactTarget {
    #[serde(default)]
    kind: Vec<String>,
}

/// Reads the workspace members that declare a `cdylib` target.
fn plugin_packages(metadata: &[u8]) -> Result<Vec<PluginPackage>, String> {
    let metadata: CargoMetadata = serde_json::from_slice(metadata)
        .map_err(|error| format!("cargo metadata did not describe workspace packages: {error}"))?;
    let mut plugins = Vec::new();
    for package in metadata.packages {
        let targets = package
            .targets
            .into_iter()
            .filter(|target| target.crate_types.iter().any(|kind| kind == "cdylib"))
            .map(|target| target.name)
            .collect::<Vec<_>>();
        if !targets.is_empty() {
            plugins.push(PluginPackage {
                id: package.id,
                name: package.name,
                targets,
            });
        }
    }
    plugins.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(plugins)
}

/// Resolves the selected package, refusing to guess in a multi-plugin workspace.
fn select_plugin_package(
    packages: &[PluginPackage],
    selected: Option<&str>,
) -> Result<PluginPackage, String> {
    let Some(selected) = selected else {
        return match packages {
            [package] if package.targets.len() == 1 => Ok(package.clone()),
            [package] => Err(format!(
                "package '{}' has multiple cdylib targets ({}); split it into one plugin per package",
                package.name,
                package.targets.join(", ")
            )),
            [] => Err(
                "the repository has no cdylib plugin package; a plugin must expose a cdylib target"
                    .to_owned(),
            ),
            _ => Err(format!(
                "workspace has multiple plugin packages ({}); select one with --package <name> or install them all with --all",
                plugin_package_names(packages)
            )),
        };
    };
    let matching: Vec<_> = packages
        .iter()
        .filter(|package| package.name == selected)
        .collect();
    match matching.as_slice() {
        [package] if package.targets.len() == 1 => Ok((**package).clone()),
        [package] => Err(format!(
            "package '{}' has multiple cdylib targets ({}); split it into one plugin per package",
            package.name,
            package.targets.join(", ")
        )),
        [] => Err(format!(
            "no plugin package named '{selected}' was found; workspace plugins: {}",
            plugin_package_names(packages)
        )),
        _ => Err(format!(
            "package name '{selected}' is ambiguous in the workspace"
        )),
    }
}

fn plugin_package_names(packages: &[PluginPackage]) -> String {
    if packages.is_empty() {
        "(none found)".to_owned()
    } else {
        packages
            .iter()
            .map(|package| package.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Whether a path is a shared library this platform loads.
fn is_library(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext == "so" || ext == "dll" || ext == "dylib")
}

/// The suffix that marks a library as disabled.
///
/// Disabling a plugin is renaming its file: the loader only opens `.so`/`.dll`
/// /`.dylib`, so a `.disabled` suffix is enough for the host to pass it by,
/// and the bytes stay where they are.
const DISABLED_SUFFIX: &str = ".disabled";

/// Whether a path is a disabled plugin library.
fn is_disabled_library(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(DISABLED_SUFFIX))
        .is_some_and(|stem| is_library(Path::new(stem)))
}

/// Every installed plugin file, enabled and disabled, in path order.
pub(crate) fn installed_entries() -> Vec<PathBuf> {
    let plugin_dir = plugin_dir();
    let mut paths = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&plugin_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if is_library(&path) || is_disabled_library(&path) {
                paths.push(path);
            }
        }
    }
    paths.sort();
    paths
}

/// The installed plugins, in file order.
///
/// `loaded` says whether this process actually loaded the library, which is
/// not the same as `enabled`: an enabled plugin whose build failed is on disk
/// and not in memory, and a disabled one that was loaded before the rename is
/// the other way around. Reporting `false` for everything made a working
/// plugin look broken.
#[must_use]
pub fn plugin_info() -> Vec<norte_code_wire::PluginInfo> {
    let sources = recorded_sources();
    installed_entries()
        .into_iter()
        .filter_map(|path| {
            let file = path.file_name()?.to_str()?.to_owned();
            let disabled = file.ends_with(".disabled");
            let name = library_stem(&path)?.to_owned();
            // The file is renamed when a plugin is disabled, and the registry
            // remembers the name it loaded under: both spellings name the same
            // library, so a plugin disabled after it loaded still reads as
            // loaded until the process restarts.
            let loaded_name =
                crate::loaded_plugin_name(file.strip_suffix(DISABLED_SUFFIX).unwrap_or(&file));
            let loaded = loaded_name.is_some();
            // The reason is only meaningful for an enabled plugin that did not
            // load: a disabled library was never tried.
            let load_error = if !loaded && !disabled {
                crate::failure_reason(&file)
            } else {
                None
            };
            let recorded = sources.get(&name);
            Some(norte_code_wire::PluginInfo {
                widgets: loaded_name
                    .as_deref()
                    .map_or_else(Vec::new, crate::offerings::widgets_for),
                tools: loaded_name
                    .as_deref()
                    .map_or_else(Vec::new, crate::offerings::tools_for),
                commands: loaded_name
                    .as_deref()
                    .map_or_else(Vec::new, crate::offerings::commands_for),
                name,
                enabled: !disabled,
                loaded,
                load_error,
                source: recorded.map(|source| source.0.clone()),
                package: recorded.and_then(|source| source.1.clone()),
            })
        })
        .collect()
}

/// Enables or disables a plugin by renaming its library.
///
/// The library stem shown in the plugin list identifies both states.
///
/// # Errors
///
/// Returns an error when the plugin is not installed or the rename fails.
pub fn set_plugin_enabled(name: &str, enabled: bool) -> Result<(), String> {
    let _write = RegistryWrite::acquire(&plugin_dir())?;
    let path = library_named(name).ok_or_else(|| format!("plugin {name} not found"))?;
    let currently_enabled = is_library(&path);
    if currently_enabled == enabled {
        return Ok(());
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("plugin {name} has no file name"))?
        .to_owned();
    let renamed = if enabled {
        let stem = file_name
            .strip_suffix(DISABLED_SUFFIX)
            .ok_or_else(|| format!("plugin {name} is not disabled"))?;
        path.with_file_name(stem)
    } else {
        path.with_file_name(format!("{file_name}{DISABLED_SUFFIX}"))
    };
    if renamed.try_exists().map_err(|e| e.to_string())? {
        return Err(format!("cannot rename {name}: destination already exists"));
    }
    std::fs::rename(&path, &renamed).map_err(|e| {
        format!(
            "could not {} {name}: {e}",
            if enabled { "enable" } else { "disable" }
        )
    })
}

/// The shared library cargo built, read out of its JSON messages.
///
/// Cargo says what it produced and where; the directory also holds the
/// libraries of every dependency, and one of those is not a plugin.
fn cdylib(messages: &[u8], package_id: &str) -> Option<PathBuf> {
    let text = String::from_utf8_lossy(messages);
    for line in text.lines() {
        let Ok(message) = serde_json::from_str::<CargoArtifact>(line) else {
            continue;
        };
        if message.reason != "compiler-artifact"
            || message.package_id.as_deref() != Some(package_id)
            || !message
                .target
                .is_some_and(|target| target.kind.iter().any(|kind| kind == "cdylib"))
        {
            continue;
        }
        for filename in &message.filenames {
            let path = PathBuf::from(filename);
            if is_library(&path) {
                return Some(path);
            }
        }
    }
    None
}

/// The last lines of what a command printed, for the error that says why it
/// failed.
///
/// The lines that matter are the last ones: everything before them is a
/// dependency's warning about a dependency.
fn tail(output: &[u8], lines: usize) -> String {
    let text = String::from_utf8_lossy(output);
    let mut kept: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    if kept.len() > lines {
        kept = kept.split_off(kept.len().saturating_sub(lines));
    }
    if kept.is_empty() {
        "no output".to_owned()
    } else {
        kept.join("\n")
    }
}

/// The recorded source (URL, and package when it came from a workspace) for
/// every installed plugin that has one.
///
/// A plugin installed before the source sidecar existed, or installed without
/// recording, is not in the map — it shows up in the list with no source.
#[must_use]
pub fn recorded_sources() -> std::collections::BTreeMap<String, (String, Option<String>)> {
    load_sources(&plugin_dir())
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "plugin source metadata is unavailable");
            std::collections::BTreeMap::new()
        })
        .into_iter()
        .map(|(stem, source)| (stem, (source.url, source.package)))
        .collect()
}

#[cfg(test)]
#[path = "../tests/unit/installer.rs"]
mod tests;
