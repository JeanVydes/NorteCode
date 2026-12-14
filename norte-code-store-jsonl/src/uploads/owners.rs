//! Immutable session ownership. Publishing a complete record with an exclusive
//! hard link makes the first owner authoritative even for independent open handles.
//! A cancelled waiter can lose its receipt; the same owner can safely retry.
use norte_code_core::uploads::UploadError;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
struct Claim {
    session: String,
    owner: String,
}

fn index_error(error: impl std::fmt::Display) -> UploadError {
    UploadError::Index(format!("jsonl session owners: {error}"))
}

fn path_for(root: &Path, session: &str) -> PathBuf {
    root.join(format!(
        "{}.json",
        norte::BlobId::of(session.as_bytes())
            .to_string()
            .replace(':', "-")
    ))
}

fn read(path: &Path) -> std::io::Result<Claim> {
    serde_json::from_reader(fs::File::open(path)?).map_err(std::io::Error::other)
}

pub(super) fn lookup(
    index: &Path,
    session: &str,
    recorded: Option<&String>,
) -> Result<Option<String>, UploadError> {
    let path = path_for(&index.with_extension("owners"), session);
    match read(&path) {
        Ok(row) if row.session == session && recorded.is_none_or(|old| old == &row.owner) => {
            Ok(Some(row.owner))
        }
        Ok(_) => Err(UploadError::ClaimRejected),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(recorded.cloned()),
        Err(e) => Err(index_error(e)),
    }
}

pub(super) fn claim(index: &Path, session: &str, owner: &str) -> Result<(), UploadError> {
    let root = index.with_extension("owners");
    fs::create_dir_all(&root).map_err(index_error)?;
    let target = path_for(&root, session);
    let temp = root.join(format!("{}.tmp", norte::SessionId::new()));
    let result = (|| {
        let mut file = fs::File::create_new(&temp).map_err(index_error)?;
        let record = Claim {
            session: session.to_owned(),
            owner: owner.to_owned(),
        };
        serde_json::to_writer(&mut file, &record).map_err(index_error)?;
        file.flush()
            .and_then(|()| file.sync_all())
            .map_err(index_error)?;
        match fs::hard_link(&temp, &target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let old = read(&target).map_err(index_error)?;
                if old.session == session && old.owner == owner {
                    Ok(())
                } else {
                    Err(UploadError::ClaimRejected)
                }
            }
            Err(e) => Err(index_error(e)),
        }
    })();
    let _ = fs::remove_file(temp);
    result
}

pub(super) fn list(
    index: &Path,
    mut owners: HashMap<String, String>,
) -> Result<HashMap<String, String>, UploadError> {
    let root = index.with_extension("owners");
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(owners),
        Err(e) => return Err(index_error(e)),
    };
    for entry in entries {
        let path = entry.map_err(index_error)?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let row = read(&path).map_err(index_error)?;
        if path != path_for(&root, &row.session)
            || owners
                .get(&row.session)
                .is_some_and(|old| old != &row.owner)
        {
            return Err(UploadError::ClaimRejected);
        }
        owners.insert(row.session, row.owner);
    }
    Ok(owners)
}

pub(super) fn remove(index: &Path, session: &str) -> Result<(), UploadError> {
    ignore_missing(fs::remove_file(path_for(
        &index.with_extension("owners"),
        session,
    )))
}

pub(super) fn clear(index: &Path) -> Result<(), UploadError> {
    let root = index.with_extension("owners");
    // Remove only claim files, not arbitrary contents of a neighboring directory.
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(index_error(e)),
    };
    for entry in entries {
        let path = entry.map_err(index_error)?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            let row = read(&path).map_err(index_error)?;
            if path != path_for(&root, &row.session) {
                return Err(UploadError::ClaimRejected);
            }
            ignore_missing(fs::remove_file(path))?;
        }
    }
    Ok(())
}

fn ignore_missing(result: std::io::Result<()>) -> Result<(), UploadError> {
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(index_error(e)),
    }
}
