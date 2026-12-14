//! Reopening a provisioned host must not bootstrap, repair or import.
use super::*;
use sea_orm::ConnectionTrait;

// query_text pads rows to 32 columns. Check the full selected prefix
// and the row count, leaving only that helper's padding out of the oracle.
fn assert_one_row(rows: &[Vec<String>], expected: &[&str]) {
    assert_eq!(rows.len(), 1);
    let selected: Vec<_> = rows
        .iter()
        .flatten()
        .take(expected.len())
        .map(String::as_str)
        .collect();
    assert_eq!(selected, expected);
}

// Inspect damaged fixtures without invoking the ordinary provisioning path.
async fn inspect(path: &Path) -> Result<SqliteStore, SqliteError> {
    let (options, owner) = guarded_options(path, Access::Host, Setup::Existing).await?;
    SqliteStore::pool(options, owner).await
}

#[tokio::test]
async fn missing_files_and_non_regular_paths_stay_untouched() -> Check {
    let root = fixture_directory()?;
    let parent = root.join("missing");
    assert!(
        SqliteStore::reopen_for_host(parent.join("db"))
            .await
            .is_err()
    );
    assert!(!parent.try_exists()?);

    let path = root.join("db");
    let lock = lock_path(&path);
    fs::write(&lock, b"lock")?;
    assert!(SqliteStore::reopen_for_host(&path).await.is_err());
    assert!(!path.try_exists()?);
    assert_eq!(fs::read(&lock)?, b"lock");
    fs::create_dir(&path)?;
    assert!(SqliteStore::reopen_for_host(&path).await.is_err());
    assert!(path.is_dir());

    let other = root.join("other");
    let sidecar = lock_path(&other);
    fs::write(&other, b"other")?;
    assert!(matches!(
        SqliteStore::reopen_for_host(&other).await,
        Err(SqliteError::Io(error)) if error.kind() == ErrorKind::NotFound
    ));
    assert!(!sidecar.try_exists()?);
    fs::create_dir(&sidecar)?;
    assert!(SqliteStore::reopen_for_host(&other).await.is_err());
    assert!(sidecar.is_dir());
    assert_eq!(fs::read(&other)?, b"other");
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn even_disappearance_between_lock_and_connect_cannot_create_a_database() -> Check {
    let root = fixture_directory()?;
    let path = root.join("db");
    fs::write(&path, [])?;
    fs::write(lock_path(&path), [])?;
    let (options, owner) = guarded_options(&path, Access::Host, Setup::Existing).await?;
    fs::remove_file(&path)?;
    assert!(SqliteStore::pool(options, owner).await.is_err());
    assert!(!path.try_exists()?);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn literal_file_and_journal_share_exclusive_ownership_after_reopen() -> Check {
    let root = fixture_directory()?;
    let name = if cfg!(windows) {
        "x%41.db"
    } else {
        "x%41?file.db"
    };
    let path = root.join(name);
    let host = SqliteStore::open_for_host(&path).await?;
    let policy = crate::SessionJournalPolicy::default();
    let journal = host.initialize_session_journal(policy).await?;
    let first = journal.acquire("one", "before", 1000).await?;
    journal.release(&first).await?;
    assert_busy(SqliteStore::reopen_for_host(&path).await);
    drop((host, journal));

    let host = SqliteStore::reopen_for_host(&path).await?;
    let journal = host.open_session_journal(policy).await?;
    assert!(!host.session_journal_requires_reconciliation().await?);
    drop(host);
    assert_busy(SqliteStore::open(&path).await);
    assert_busy(SqliteStore::reopen_for_host(&path).await);
    let second = journal.acquire("one", "after", 1000).await?;
    assert!(second.fencing_token > first.fencing_token);
    journal.release(&second).await?;
    drop(journal);
    drop(SqliteStore::reopen_for_host(&path).await?);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn wrong_journal_mode_is_not_changed() -> Check {
    let root = fixture_directory()?;
    let path = root.join("db");
    let host = SqliteStore::open_for_host(&path).await?;
    let before = host.query_text("PRAGMA journal_mode = DELETE").await;
    assert_one_row(&before, &["delete"]);
    host.db().close_by_ref().await?;
    drop(host);
    assert!(SqliteStore::reopen_for_host(&path).await.is_err());
    let host = inspect(&path).await?;
    assert_eq!(host.query_text("PRAGMA journal_mode").await, before);
    drop(host);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn incomplete_host_schema_is_not_repaired() -> Check {
    let root = fixture_directory()?;
    for (index, damage) in [
        "DROP TABLE settings",
        "ALTER TABLE logical_sessions RENAME COLUMN provider TO missing",
        "DROP VIEW pending_steer_blobs",
        "DROP TRIGGER replay_usage_delete",
        "DROP TABLE raep_session_owners;
         CREATE TABLE raep_session_owners(session_id TEXT, owner TEXT NOT NULL)",
    ]
    .into_iter()
    .enumerate()
    {
        let path = root.join(format!("{index}.db"));
        let host = SqliteStore::open_for_host(&path).await?;
        host.db().execute_unprepared(damage).await?;
        let schema = "SELECT name, sql FROM main.sqlite_schema ORDER BY name";
        let before = host.query_text(schema).await;
        drop(host);
        assert!(
            SqliteStore::reopen_for_host(&path).await.is_err(),
            "{damage}"
        );
        let host = inspect(&path).await?;
        assert_eq!(host.query_text(schema).await, before);
    }
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn a_pending_legacy_upload_needs_explicit_provisioning() -> Check {
    let root = fixture_directory()?;
    let path = root.join("sessions.db");
    drop(SqliteStore::open_for_host(&path).await?);
    let old = SqliteStore::open(path.with_extension("uploads.db")).await?;
    let rows = "SELECT upload_id, session_id, owner FROM raep_uploads";
    let owners = "SELECT session_id, owner FROM raep_session_owners";
    let receipt = "SELECT id FROM raep_asset_migration";
    old.execute(
        "INSERT INTO raep_uploads(upload_id, session_id, owner, blob_id, mime_type, bytes, sha256, expires_at)
         VALUES('upload','one','owner','blob','text/plain',1,'sha',0)",
        vec![],
    ).await?;
    let expected = old.query_text(rows).await;
    assert_one_row(&expected, &["upload", "one", "owner"]);
    assert!(SqliteStore::reopen_for_host(&path).await.is_err());
    let host = inspect(&path).await?;
    for query in [rows, owners, receipt] {
        assert_eq!(host.query_text(query).await.len(), 0);
    }
    assert_eq!(old.query_text(rows).await, expected);
    drop((old, host));
    drop(SqliteStore::open_for_host(&path).await?);
    let host = SqliteStore::reopen_for_host(&path).await?;
    assert_eq!(host.query_text(rows).await, expected);
    assert_one_row(&host.query_text(owners).await, &["one", "owner"]);
    assert_one_row(&host.query_text(receipt).await, &["1"]);
    drop(host);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn duplicate_descriptor_does_not_extend_the_logical_owner() -> Check {
    let root = fixture_directory()?;
    let path = root.join("db");
    fs::write(&path, [])?;
    let (_, first) = acquire(&path, Access::Host, Setup::Provision)?;
    // Like a descriptor inherited across fork, not another store port.
    let (_, descriptor) = first.guard.as_ref().ok_or("missing guard")?;
    let inherited = descriptor.0.try_clone()?;
    let last = first.clone();
    drop(first);
    assert!(matches!(
        acquire(&path, Access::Host, Setup::Existing),
        Err(error) if error.kind() == ErrorKind::WouldBlock
    ));
    drop(last);
    let (_, next) = acquire(&path, Access::Host, Setup::Existing)?;
    drop(inherited);
    assert!(matches!(
        acquire(&path, Access::Host, Setup::Existing),
        Err(error) if error.kind() == ErrorKind::WouldBlock
    ));
    drop(next);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn alias_uses_the_real_lock_and_rejects_a_symlink_lock() -> Check {
    use std::os::unix::fs::symlink;

    let root = fixture_directory()?;
    let target = root.join("real.db");
    let alias = root.join("alias.db");
    let host = SqliteStore::open_for_host(&target).await?;
    symlink(&target, &alias)?;
    assert_busy(SqliteStore::reopen_for_host(&alias).await);
    drop(host);
    drop(SqliteStore::reopen_for_host(&alias).await?);
    assert!(!lock_path(&alias).try_exists()?);
    let other = root.join("other.db");
    fs::write(&other, [])?;
    symlink(lock_path(&target), lock_path(&other))?;
    assert!(matches!(
        SqliteStore::reopen_for_host(&other).await,
        Err(SqliteError::Io(error)) if error.kind() == ErrorKind::InvalidInput
    ));
    fs::remove_dir_all(root)?;
    Ok(())
}

#[path = "ordinary.rs"]
mod ordinary;
