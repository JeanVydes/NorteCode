//! A resident library can be reactivated only if it is the startup artifact.
//! No path is opened as executable during reconciliation.
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    path::Path,
    sync::{LazyLock, Mutex},
};

type Fingerprint = [u8; 32];
#[derive(Clone)]
pub(crate) struct LibraryIdentity {
    pub file: String,
    pub hash: Option<Fingerprint>,
}
type ResidentFiles = BTreeMap<String, (String, LibraryIdentity)>;
static IDENTITIES: LazyLock<Mutex<ResidentFiles>> = LazyLock::new(Mutex::default);
pub(super) fn files() -> Vec<String> {
    IDENTITIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .keys()
        .cloned()
        .collect()
}
pub(super) fn declared_name(file: &str) -> Option<String> {
    IDENTITIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(file)
        .map(|(name, _)| name.clone())
}
pub(crate) fn digest(path: &Path) -> Option<Fingerprint> {
    let mut file = File::open(path).ok()?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = std::io::Read::read(&mut file, &mut buffer).ok()?;
        if count == 0 {
            break;
        }
        hash.update(buffer.get(..count)?);
    }
    Some(hash.finalize().into())
}
pub(crate) fn remember(path: &Path, name: &str, before: Option<Fingerprint>) {
    let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let hash = before.filter(|hash| Some(*hash) == digest(path));
    IDENTITIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(file.to_owned())
        .or_insert_with(|| {
            (
                name.to_owned(),
                LibraryIdentity {
                    file: file.to_owned(),
                    hash,
                },
            )
        });
}
pub(crate) fn identities() -> BTreeMap<String, LibraryIdentity> {
    IDENTITIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .values()
        .cloned()
        .collect()
}
