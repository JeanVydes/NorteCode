//! The key one identity has in an index: a session's name, a child's slot.

use norte_code_wire::SessionKey;

/// The identity an index is keyed by.
///
/// It is the session's own key, spelled once so an index and a lookup cannot
/// disagree about whether a name is a `String` or a `SessionKey`.
pub type Identity = SessionKey;

/// Finds the key of a session by the engine id it maps to.
///
/// One owner of the map does this under its lock: a caller that iterated the
/// map itself would hold the lock for the whole lookup and still be able to
/// miss a session inserted between its scan and its use.
pub fn key_in(
    sessions: &std::collections::BTreeMap<Identity, crate::service::session_record::SessionRecord>,
    id: norte::SessionId,
) -> Option<Identity> {
    sessions
        .iter()
        .find(|(_, record)| record.id() == id)
        .map(|(key, _)| key.clone())
}
