//! Install the CLI's bundled operations skill.

use std::fs;
use std::io;
use std::path::Path;

use norte_code_protocol::config::{CliConfig, ensure_user_cli_config, user_cli_path};
use sha2::{Digest, Sha256};

const SKILL: &str = include_str!("../assets/norte-code/SKILL.md");
const SERVICE_JSON: &str = include_str!("../assets/norte-code/service-json.md");
const PROVIDERS_MODELS: &str = include_str!("../assets/norte-code/providers-models.md");
const CLI_JSON: &str = include_str!("../assets/norte-code/cli-json.md");
const DIRECTORY: &str = "norte-code";
const MARKER: &str = ".norte-code-managed";
/// The files the managed skill owns, at their path inside the directory.
const FILES: [(&str, &str); 4] = [
    ("SKILL.md", SKILL),
    ("service-json.md", SERVICE_JSON),
    ("providers-models.md", PROVIDERS_MODELS),
    ("cli-json.md", CLI_JSON),
];

pub(crate) fn sync() -> Result<(), Box<dyn std::error::Error>> {
    let Some(path) = ensure_user_cli_config()?.or_else(user_cli_path) else {
        return Err(
            io::Error::new(io::ErrorKind::NotFound, "no user configuration directory").into(),
        );
    };
    let config = CliConfig::load(Some(&path), None)?.config;
    let root = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "configuration has no parent"))?
        .join("skills");
    sync_at(&root, config.norte_code_skill)?;
    Ok(())
}

fn sync_at(root: &Path, enabled: bool) -> io::Result<()> {
    let directory = root.join(DIRECTORY);
    let marker = directory.join(MARKER);
    if enabled {
        match fs::create_dir_all(root).and_then(|()| fs::create_dir(&directory)) {
            Ok(()) => {
                install(&directory)?;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && directory.is_dir() => {
                if marker.is_file() {
                    install(&directory)?;
                }
            }
            Err(error) => return Err(error),
        }
    } else if marker.is_file() {
        for (name, _) in FILES {
            match fs::remove_file(directory.join(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        fs::remove_file(marker)?;
        match fs::remove_dir(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Writes the bundled files, keeping any the user changed.
///
/// The marker records the hash of every file the CLI wrote. A file whose
/// contents still match its record is the CLI's own and is refreshed after an
/// upgrade; a file that differs was edited and is left alone. A file with no
/// record belongs to an older release that kept no hashes, and the CLI cannot
/// tell an edit from a leftover, so it keeps it.
fn install(directory: &Path) -> io::Result<()> {
    let marker = directory.join(MARKER);
    let recorded = fs::read_to_string(&marker).unwrap_or_default();
    let mut entries = Vec::new();
    for (name, content) in FILES {
        let path = directory.join(name);
        let current_digest = digest(content);
        let existing = fs::read_to_string(&path);
        let keep = match (&existing, recorded_entry(&recorded, name)) {
            (Ok(current), Some(previous)) => digest(current) != previous,
            (Ok(_), None) => true,
            (Err(_), _) => false,
        };
        if !keep {
            fs::write(&path, content)?;
            entries.push(format!("{name} {current_digest}"));
        } else if let Some(previous) = recorded_entry(&recorded, name) {
            entries.push(format!("{name} {previous}"));
        }
    }
    let mut marker_body = String::from("managed by norte-code-cli\n");
    for entry in entries {
        marker_body.push_str(&entry);
        marker_body.push('\n');
    }
    fs::write(&marker, marker_body)
}

fn digest(content: &str) -> String {
    let hash = Sha256::digest(content.as_bytes());
    hash.iter().fold(String::new(), |mut out, byte| {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn recorded_entry(marker: &str, name: &str) -> Option<String> {
    marker.lines().find_map(|line| {
        let (file, hash) = line.split_once(' ')?;
        (file == name).then(|| hash.to_owned())
    })
}

#[cfg(test)]
#[path = "../tests/unit/skill_install.rs"]
mod tests;
