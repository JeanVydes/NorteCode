//! Explicit offline cutover of a previously reviewed pre-journal copy only.
use super::{
    ConnectionTrait, DatabaseTransaction, Error, SqliteStore, backend, bootstrap::Access, sql,
};
use crate::{SESSION_JOURNAL_POLICY, creation};

impl SqliteStore {
    /// Adopt an operator-approved, offline **copy** of a known pre-journal root.
    /// Never call on startup, on an original, or after a failed reopen. The
    /// caller must establish backup provenance, complete workspace/owner and
    /// profile mapping, graph consistency and absence of unresolved effects.
    /// This cannot detect restoration to a point before journal installation.
    /// New creation receipts start empty. No historical invocation is imported.
    ///
    /// # Errors
    /// Refuses incompatible roots, missing owners, or evidence of either
    /// namespace. After any error inspect the copy; never retry implicitly.
    pub async fn adopt_pre_journal_copy(path: impl AsRef<std::path::Path>) -> Result<Self, Error> {
        let store = Self::reopen_for_host(path).await.map_err(backend)?;
        drop(
            store
                .host_journal(SESSION_JOURNAL_POLICY, Access::AdoptCopy, None)
                .await?,
        );
        Ok(store)
    }
}

pub(super) async fn install(tx: &DatabaseTransaction) -> Result<(), Error> {
    let invalid = tx
        .query_one_raw(sql(
            "SELECT 1 WHERE EXISTS (
            SELECT 1 FROM main.sqlite_schema WHERE lower(name) GLOB 'session_creation*'
               OR lower(tbl_name) GLOB 'session_creation*'
         ) OR EXISTS (
            SELECT 1 FROM logical_sessions l
            LEFT JOIN sessions s ON s.id=l.norte
            LEFT JOIN raep_session_owners o ON o.session_id=l.key
            WHERE s.id IS NULL OR typeof(o.owner)<>'text' OR trim(o.owner)=''
               OR json_type(l.stats,'$.agent_profile') IS NOT 'text'
               OR coalesce(trim(json_extract(l.stats,'$.agent_profile')),'')=''
         ) OR EXISTS (
            SELECT 1 FROM raep_session_owners o
            LEFT JOIN logical_sessions l ON l.key=o.session_id WHERE l.key IS NULL
         )",
            [],
        ))
        .await
        .map_err(backend)?;
    if invalid.is_some() {
        return Err(Error::Integrity("ambiguous pre-journal copy".into()));
    }
    creation::initialize(tx).await.map_err(backend)
}
