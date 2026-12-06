//! Reading and changing one value of `service.json` by path.
//!
//! The file is edited through the loader's own types: the candidate document is
//! parsed and validated as a [`ServiceConfig`] before anything is written, so a
//! key the schema does not define, a value of the wrong type or a setting out of
//! range is refused with the same message the service would give at startup.
//!
//! Paths name the document as JSON does: `agents.0.tools.disabled`, or
//! `agents.norte-code.tools.disabled` to pick an agent by name instead of by
//! position. Array indexes are numbers and object keys are names.

use std::fs;
use std::path::{Path, PathBuf};

use norte_code_protocol::config::{
    ServiceConfig, atomic_write_with, ensure_user_service_config, user_config_path,
};

use crate::output;

/// One step of a path: a key, or an index into an array.
enum Step {
    Key(String),
    Index(usize),
}

fn parse_path(path: &str) -> Result<Vec<Step>, String> {
    if path.trim().is_empty() {
        return Err("a path is required, such as `agents.0.tools.disabled`".to_owned());
    }
    path.split('.')
        .map(|part| {
            if part.is_empty() {
                return Err(format!("`{path}` has an empty step"));
            }
            Ok(match part.parse::<usize>() {
                Ok(index) => Step::Index(index),
                Err(_) => Step::Key(part.to_owned()),
            })
        })
        .collect()
}

/// The document a command works on, and where it lives.
fn load() -> Result<(PathBuf, serde_json::Value), String> {
    ensure_user_service_config().map_err(|error| error.to_string())?;
    let path = user_config_path().ok_or("could not resolve service.json path")?;
    let value = read_document(&path)?;
    Ok((path, value))
}

fn read_document(path: &Path) -> Result<serde_json::Value, String> {
    let raw = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&raw).map_err(|error| format!("could not parse service.json: {error}"))
}

/// Validates a document exactly as the service would load it.
///
/// A key the schema does not define is refused too: the loader ignores it, so
/// a typo would otherwise be written and silently change nothing.
fn validate(value: &serde_json::Value) -> Result<ServiceConfig, String> {
    if let Some(key) = unknown_key(value)? {
        return Err(format!("`{key}` is not a field the service reads"));
    }
    let raw = serde_json::to_string(value).map_err(|error| error.to_string())?;
    let path = std::env::temp_dir().join(format!(
        "norte-service-candidate-{}.json",
        std::process::id()
    ));
    fs::write(&path, raw).map_err(|error| error.to_string())?;
    let result = ServiceConfig::load(Some(&path), None);
    let _ = fs::remove_file(&path);
    result.map_err(|error| error.to_string())
}

/// The first key of a document that the loader would ignore.
fn unknown_key(document: &serde_json::Value) -> Result<Option<String>, String> {
    let mut unknown = Vec::new();
    if document.get("agents").is_some() {
        let _: ServiceConfig = serde_ignored::deserialize(document.clone(), |path| {
            unknown.push(path.to_string());
        })
        .map_err(|error| error.to_string())?;
    } else {
        let mut single = document.clone();
        if let Some(object) = single.as_object_mut() {
            object.remove("raep_limits");
        }
        let _: norte_code_protocol::config::Agent =
            serde_ignored::deserialize(single, |path| unknown.push(path.to_string()))
                .map_err(|error| error.to_string())?;
    }
    Ok(unknown.into_iter().next())
}

/// Resolves a path against the document, naming the step that failed.
fn resolve<'a>(
    value: &'a serde_json::Value,
    steps: &[Step],
) -> Result<&'a serde_json::Value, String> {
    let mut current = value;
    for (position, step) in steps.iter().enumerate() {
        let next = match step {
            Step::Key(key) => current.get(key.as_str()),
            Step::Index(index) => current.get(*index),
        };
        current = next.ok_or_else(|| {
            format!(
                "no value at `{}`",
                steps[..=position]
                    .iter()
                    .map(render_step)
                    .collect::<Vec<_>>()
                    .join(".")
            )
        })?;
    }
    Ok(current)
}

fn render_step(step: &Step) -> String {
    match step {
        Step::Key(key) => key.clone(),
        Step::Index(index) => index.to_string(),
    }
}

/// Reads one value.
pub(crate) fn get(path: &str) -> Result<(), String> {
    let (file, document) = load()?;
    let value = resolve(&document, &parse_path(path)?)?;
    output::print_kv("file", &file.display().to_string());
    output::print_kv(
        path,
        &serde_json::to_string_pretty(value).unwrap_or_default(),
    );
    Ok(())
}

/// Sets values and writes the file only when the result is valid.
///
/// Each assignment is `PATH=VALUE`. The value is read as JSON, so `true`, `7`,
/// `["read"]` and `"text"` keep their type; a bare word that is not JSON is
/// taken as a string. Every assignment is applied to one document and the
/// result is validated once, so a pair that is only valid together
/// (`default_provider` and `default_model`) can be set in one call.
pub(crate) fn set(assignments: &[String]) -> Result<(), String> {
    let mut parsed = Vec::new();
    for assignment in assignments {
        let (path, raw) = assignment
            .split_once('=')
            .ok_or_else(|| format!("`{assignment}` is not PATH=VALUE"))?;
        let value: serde_json::Value =
            serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_owned()));
        parsed.push((parse_path(path)?, value));
    }
    let (file, mut document) = load()?;
    let before = text(&document);
    for (steps, value) in parsed {
        assign(&mut document, &steps, value)?;
    }
    validate(&document)?;
    let after = text(&document);
    atomic_write_with(&file, after.as_bytes(), false).map_err(|error| error.to_string())?;
    print_diff(&before, &after);
    output::print_kv("file", &file.display().to_string());
    println!(
        "  {} the service reads it at startup: ask the user to restart it",
        output::muted("→")
    );
    Ok(())
}

fn assign(
    document: &mut serde_json::Value,
    steps: &[Step],
    value: serde_json::Value,
) -> Result<(), String> {
    let Some((last, parents)) = steps.split_last() else {
        *document = value;
        return Ok(());
    };
    let parent = resolve_mut(document, parents)?;
    match (parent, last) {
        (serde_json::Value::Object(map), Step::Key(key)) => {
            map.insert(key.clone(), value);
            Ok(())
        }
        (serde_json::Value::Array(items), Step::Index(index)) if *index == items.len() => {
            items.push(value);
            Ok(())
        }
        (serde_json::Value::Array(items), Step::Index(index)) => {
            let len = items.len();
            let slot = items
                .get_mut(*index)
                .ok_or_else(|| format!("no entry {index}; the array has {len} items"))?;
            *slot = value;
            Ok(())
        }
        (serde_json::Value::Object(_), Step::Index(index)) => {
            Err(format!("`{index}` indexes an object, which has keys"))
        }
        (serde_json::Value::Array(_), Step::Key(key)) => Err(format!(
            "`{key}` names a key inside an array, which has indexes"
        )),
        _ => Err("the parent of the last step is not a container".to_owned()),
    }
}

fn resolve_mut<'a>(
    value: &'a mut serde_json::Value,
    steps: &[Step],
) -> Result<&'a mut serde_json::Value, String> {
    let mut current = value;
    for (position, step) in steps.iter().enumerate() {
        let next = match step {
            Step::Key(key) if current.get(key.as_str()).is_none() => {
                let inserted = match current {
                    serde_json::Value::Object(map) => {
                        map.insert(
                            key.clone(),
                            serde_json::Value::Object(serde_json::Map::new()),
                        );
                        true
                    }
                    _ => false,
                };
                inserted.then(|| current.get_mut(key.as_str())).flatten()
            }
            Step::Key(key) => current.get_mut(key.as_str()),
            Step::Index(index) => current.get_mut(*index),
        };
        current = next.ok_or_else(|| {
            format!(
                "no value at `{}`",
                steps[..=position]
                    .iter()
                    .map(render_step)
                    .collect::<Vec<_>>()
                    .join(".")
            )
        })?;
    }
    Ok(current)
}

/// Validates a file without touching anything.
pub(crate) fn validate_file(file: Option<&Path>) -> Result<(), String> {
    let path = match file {
        Some(path) => path.to_path_buf(),
        None => user_config_path().ok_or("could not resolve service.json path")?,
    };
    let document = read_document(&path)?;
    let config = validate(&document)?;
    output::print_kv("file", &path.display().to_string());
    output::print_kv("agents", &config.agents.len().to_string());
    output::print_kv("default agent", &config.default_agent);
    println!("  {} the file is valid", output::ok("✓"));
    Ok(())
}

fn print_diff(before: &str, after: &str) {
    for line in diff(before, after) {
        println!("{line}");
    }
}

/// The document as the file holds it, so a diff shows real lines.
fn text(document: &serde_json::Value) -> String {
    let mut body = serde_json::to_string_pretty(document).unwrap_or_default();
    body.push('\n');
    body
}

/// The lines that changed, marked with their sign.
fn diff(before: &str, after: &str) -> Vec<String> {
    let before: Vec<&str> = before.lines().collect();
    let after: Vec<&str> = after.lines().collect();
    let common_start = before
        .iter()
        .zip(&after)
        .take_while(|(left, right)| left == right)
        .count();
    let common_end = before
        .iter()
        .rev()
        .zip(after.iter().rev())
        .take(before.len().min(after.len()).saturating_sub(common_start))
        .take_while(|(left, right)| left == right)
        .count();
    let mut lines = Vec::new();
    for line in &before[common_start..before.len() - common_end] {
        lines.push(format!("{} {line}", output::red("-")));
    }
    for line in &after[common_start..after.len() - common_end] {
        lines.push(format!("{} {line}", output::ok("+")));
    }
    lines
}

#[cfg(test)]
#[path = "../tests/unit/config.rs"]
mod tests;
