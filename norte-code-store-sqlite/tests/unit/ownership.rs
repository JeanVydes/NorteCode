//! File-backed host ownership is independent of journal lease expiry.
use super::*;

#[path = "reopen.rs"]
mod reopen;

type Check = Result<(), Box<dyn std::error::Error>>;

fn fixture_directory() -> io::Result<PathBuf> {
    let path = std::env::temp_dir().join(format!("nc-sqlite-owner-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&path)?;
    Ok(path)
}

fn assert_busy(opened: Result<SqliteStore, SqliteError>) {
    assert!(matches!(
        opened,
        Err(SqliteError::Io(error)) if error.kind() == ErrorKind::WouldBlock
    ));
}

#[tokio::test]
async fn exclusion_precedes_creation_and_tracks_the_exact_filename() -> Check {
    let root = fixture_directory()?;
    let name = if cfg!(windows) {
        "literal%41.db"
    } else {
        "literal%41?file.db"
    };
    let path = root.join("new").join(name);
    let (target, guard) = acquire(&path, Access::Host, Setup::Provision)?;
    assert_busy(SqliteStore::open(&path).await);
    assert_busy(SqliteStore::open_for_host(&path).await);
    assert!(!path.try_exists()?);
    drop(guard);
    let one = SqliteStore::open(&path).await?;
    let two = SqliteStore::open(&path).await?;
    assert_eq!(target, path.canonicalize()?);
    assert!(path.metadata()?.len() > 0);
    assert_busy(SqliteStore::open_for_host(&path).await);
    drop(one);
    assert_busy(SqliteStore::open_for_host(&path).await);
    drop(two);
    let host = SqliteStore::open_for_host(&path).await?;
    assert_busy(SqliteStore::open(&target).await);
    assert_busy(SqliteStore::open_for_host(&target).await);
    drop(host);
    assert!(lock_path(&target).is_file());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn derived_ports_hold_ownership_until_the_last_clone_drops() -> Check {
    let root = fixture_directory()?;
    let path = root.join("sessions.db");
    let host = SqliteStore::open_for_host(&path).await?;
    let uploads = Arc::new(host.uploads());
    let retained = uploads.clone();
    drop((host, uploads));
    assert_busy(SqliteStore::open_for_host(&path).await);
    drop(retained);
    let host = SqliteStore::open_for_host(&path).await?;
    let replay = host.replay(1024);
    drop(host);
    assert_busy(SqliteStore::open(&path).await);
    drop(replay);
    let policy = crate::SessionJournalPolicy::default();
    for store in [
        SqliteStore::in_memory().await?,
        SqliteStore::open(&path).await?,
    ] {
        assert!(store.initialize_session_journal(policy).await.is_err());
        assert!(store.open_session_journal(policy).await.is_err());
    }
    let host = SqliteStore::open_for_host(&path).await?;
    assert!(host.open_session_journal(policy).await.is_err());
    let journal = host.initialize_session_journal(policy).await?;
    let lease = journal.acquire("s", "first", 1000).await?;
    journal.release(&lease).await?;
    drop(host);
    assert_busy(SqliteStore::open_for_host(&path).await);
    drop(journal);
    let shared = SqliteStore::open(&path).await?;
    assert!(shared.open_session_journal(policy).await.is_err());
    assert!(
        shared
            .session_journal_requires_reconciliation()
            .await
            .is_err()
    );
    drop(shared);
    let host = SqliteStore::open_for_host(&path).await?;
    assert!(host.initialize_session_journal(policy).await.is_err());
    let reopened = host.open_session_journal(policy).await?;
    assert!(reopened.acquire("s", "second", 1000).await?.fencing_token > lease.fencing_token);
    drop((reopened, host));
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn startup_detects_orphaned_nonterminal_work_without_claiming_it() -> Check {
    let root = fixture_directory()?;
    let host = SqliteStore::open_for_host(root.join("sessions.db")).await?;
    let missing = host.session_journal_requires_reconciliation().await;
    assert!(missing.is_err());
    let policy = crate::SessionJournalPolicy::default();
    drop(host.initialize_session_journal(policy).await?);
    assert!(!host.session_journal_requires_reconciliation().await?);
    // The directory has no such session. A global guard must still find it.
    host.execute(
        "INSERT INTO raep_journal_operations(operation,resource,fingerprint,phase,prepared)
         VALUES(X'01','orphan',zeroblob(32),'flight',zeroblob(1048576))",
        vec![],
    )
    .await?;
    let state = "SELECT phase, length(prepared), execution FROM raep_journal_operations";
    let leases = "SELECT resource FROM raep_journal_leases";
    for mutation in [
        None,
        Some("UPDATE raep_journal_operations SET phase='uncertain'"),
        Some(
            "UPDATE raep_journal_operations SET phase='settled', prepared=NULL,
         outcome=X'11', recorded_at=0, execution='pending', checkpoint=X'22'",
        ),
    ] {
        if let Some(sql) = mutation {
            host.execute(sql, vec![]).await?;
        }
        let before = host.query_text(state).await;
        assert!(host.session_journal_requires_reconciliation().await?);
        assert_eq!(host.query_text(state).await, before);
        assert_eq!(host.query_text(leases).await.len(), 0);
    }
    host.execute(
        "UPDATE raep_journal_operations SET execution=NULL, checkpoint=NULL",
        vec![],
    )
    .await?;
    assert!(!host.session_journal_requires_reconciliation().await?);
    drop(host);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn a_non_regular_sidecar_never_opens_a_database() -> Check {
    let root = fixture_directory()?;
    let path = root.join("sessions.db");
    fs::create_dir(lock_path(&path))?;
    assert!(SqliteStore::open_for_host(&path).await.is_err());
    assert!(!path.try_exists()?);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{os::unix::fs::symlink, time::Duration};
    use tokio::{process::Command, time::timeout};

    const MODE: &str = "NC_SQLITE_OWNER_CHILD";
    const EXIT: i32 = 75;

    #[tokio::test]
    async fn migrate_only_the_legacy_uploads_beside_the_requested_alias() -> Check {
        use norte_code_core::uploads::{UploadIndex, UploadRecord};

        let root = fixture_directory()?;
        let target = root.join("real.db");
        let alias = root.join("sessions.db");
        fs::write(&target, [])?;
        symlink(&target, &alias)?;
        let receipt = UploadRecord {
            id: "upl_old".into(),
            session_id: "seeded".into(),
            owner: Some("owner-one".into()),
            blob_id: "blob-old".into(),
            mime_type: "image/png".into(),
            bytes: 3,
            sha256: "sha".into(),
            expires_at: 0,
            referenced: false,
            details: None,
        };
        let wrong = UploadRecord {
            id: "upl_other".into(),
            owner: Some("owner-two".into()),
            ..receipt.clone()
        };
        for (path, row) in [(&alias, &receipt), (&target, &wrong)] {
            let old = SqliteStore::open(path.with_extension("uploads.db")).await?;
            old.uploads().insert(row.clone()).await?;
        }
        // Opening the physical path after migration must not import its
        // unrelated sibling or change the owner chosen on the first open.
        for path in [&alias, &target] {
            let host = SqliteStore::open_for_host(path).await?;
            let uploads = host.uploads();
            assert_eq!(
                uploads.session_owner(&receipt.session_id).await?,
                receipt.owner
            );
            assert_eq!(uploads.get(&receipt.id).await?.as_ref(), Some(&receipt));
            assert!(uploads.get(&wrong.id).await?.is_none());
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[tokio::test]
    async fn reject_dangling_database_links_hard_links_and_redirected_locks() -> Check {
        let root = fixture_directory()?;
        let target = root.join("real.db");
        let alias = root.join("alias.db");
        symlink(&target, &alias)?;
        assert!(SqliteStore::open_for_host(&alias).await.is_err());
        assert!(!target.try_exists()?);
        fs::write(&target, [])?;
        fs::hard_link(&target, root.join("hard.db"))?;
        assert!(SqliteStore::open(&target).await.is_err());
        let other = root.join("other.db");
        let redirect = root.join("redirect");
        fs::write(&redirect, b"untouched")?;
        symlink(&redirect, lock_path(&other))?;
        assert!(SqliteStore::open_for_host(&other).await.is_err());
        assert!(!other.try_exists()?);
        assert_eq!(fs::read(redirect)?, b"untouched");
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "child opener for the cross-process ownership test"]
    async fn child_opener() -> Check {
        let Ok(mode) = std::env::var(MODE) else {
            return Ok(());
        };
        let root = std::env::current_dir()?;
        let id = root
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("nc-sqlite-owner-"))
            .ok_or("not a fixture")?;
        uuid::Uuid::parse_str(id)?;
        let alias = root.join("alias.db");
        let _host = if mode == "contended" {
            assert_busy(SqliteStore::open_for_host(&alias).await);
            assert_busy(SqliteStore::open(&alias).await);
            None
        } else {
            assert_eq!(mode, "available");
            Some(SqliteStore::open_for_host(alias).await?)
        };
        // No explicit close or Rust drop. The OS must release the lock.
        std::process::exit(EXIT);
    }

    async fn contender(directory: &Path, mode: &str) -> Check {
        let (_, module) = module_path!()
            .split_once("::")
            .ok_or("missing test module")?;
        let status = timeout(
            Duration::from_secs(30),
            Command::new(std::env::current_exe()?)
                .args(["--ignored", "--exact"])
                .arg(format!("{module}::child_opener"))
                .current_dir(directory)
                .env(MODE, mode)
                .kill_on_drop(true)
                .status(),
        )
        .await??;
        assert_eq!(status.code(), Some(EXIT), "child did not reach {mode}");
        Ok(())
    }

    #[tokio::test]
    async fn aliases_contend_across_processes_and_process_exit_releases_the_lock() -> Check {
        let root = fixture_directory()?;
        let real = root.join("real");
        fs::create_dir(&real)?;
        symlink(&real, root.join("link"))?;
        let path = real.join("sessions.db");
        let host = SqliteStore::open_for_host(root.join("link/sessions.db")).await?;
        symlink(&path, root.join("alias.db"))?;
        contender(&root, "contended").await?;
        drop(host);
        contender(&root, "available").await?;
        drop(SqliteStore::open_for_host(&path).await?);
        assert!(lock_path(&path).is_file());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
