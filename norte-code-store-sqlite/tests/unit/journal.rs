//! Independent pools contend on one file; a lease is not a principal binding.

use std::sync::atomic::{AtomicI64, Ordering};

use super::{Error, Journal, SqliteStore, encoded};
use norte_code_core::uploads::UploadIndex;

const SESSION: &str = "sesión-東京";
const OWNER: &str = "process-a";

#[tokio::test]
async fn two_pools_contend_renew_and_fence_expired_writers() -> Result<(), Error> {
    let directory = std::env::temp_dir().join(format!("norte-fence-{}", uuid::Uuid::new_v4()));
    let file = directory.join("sessions.db");
    let now = AtomicI64::new(100);
    let clock = || now.load(Ordering::SeqCst);
    let (successor, head) = {
        let one = SqliteStore::open(&file).await.expect("first pool");
        let two = SqliteStore::open(&file).await.expect("second pool");
        let a = Journal::create(&one, clock).await?;
        let b = Journal::open(&two, clock).await?;
        let (first, second) = tokio::join!(
            a.acquire(SESSION, OWNER, 10),
            b.acquire(SESSION, "process-b", 10),
        );
        let winner = match (first, second) {
            (Ok(lease), Err(Error::LeaseHeld)) | (Err(Error::LeaseHeld), Ok(lease)) => lease,
            others => panic!("expected exactly one winner: {others:?}"),
        };
        let old = winner.fencing_token;
        let head = a.head(SESSION, old).await?;
        assert_ne!(head.0.as_str(), SESSION);
        assert_eq!(head.1, 0);
        now.store(109, Ordering::SeqCst);
        let renewed = b.acquire(SESSION, &winner.owner, 30).await?;
        assert_eq!(renewed.fencing_token, old);
        assert_eq!(renewed.expires_at_millis, 139);
        now.store(110, Ordering::SeqCst);
        assert_eq!(a.acquire(SESSION, "other", 10).await, Err(Error::LeaseHeld));
        now.store(139, Ordering::SeqCst);
        let stale = Error::StaleOwner { fencing_token: old };
        assert_eq!(a.head(SESSION, old).await, Err(stale.clone()));
        let successor = b.acquire(SESSION, &winner.owner, 10).await?;
        assert!(successor.fencing_token > old);
        a.release(&winner).await?;
        assert_eq!(a.remove(SESSION, old).await, Err(stale));
        assert_eq!(b.head(SESSION, successor.fencing_token).await?, head);
        assert_eq!(
            one.uploads().session_owner(SESSION).await.expect("ACL"),
            None
        );
        (successor, head)
    };
    {
        let reopened = SqliteStore::open(&file).await.expect("reopen");
        let journal = Journal::open(&reopened, clock).await?;
        assert_eq!(
            journal.acquire(SESSION, "other", 10).await,
            Err(Error::LeaseHeld)
        );
        assert_eq!(journal.head(SESSION, successor.fencing_token).await?, head);
        journal.release(&successor).await?;
        let next = journal.acquire(SESSION, "next", 20).await?;
        assert!(next.fencing_token > successor.fencing_token);
        assert_eq!(journal.head(SESSION, next.fencing_token).await?, head);
    }
    let _ = std::fs::remove_dir_all(directory);
    Ok(())
}

#[tokio::test]
async fn retirement_preserves_ownership_and_rotates_only_the_fenced_stream() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let journal = Journal::create(&store, || 1).await?;
    let lease = journal.acquire(SESSION, OWNER, 10).await?;
    let token = lease.fencing_token;
    let other = journal.acquire("peer", OWNER, 10).await?.fencing_token;
    assert!(other > token);
    let original = journal.head(SESSION, token).await?;
    let peer = journal.head("peer", other).await?;
    assert_ne!(original.0, peer.0);
    assert_eq!(
        journal.remove(SESSION, other).await,
        Err(Error::StaleOwner {
            fencing_token: other
        })
    );
    store
        .execute(
            "UPDATE raep_journal_heads SET high_water = ? WHERE resource = ?",
            vec![encoded(u64::MAX), SESSION.into()],
        )
        .await
        .expect("seed full-width HWM");
    assert_eq!(journal.head(SESSION, token).await?.1, u64::MAX);
    journal.remove(SESSION, token).await?;
    let reset = journal.head(SESSION, token).await?;
    assert_ne!(reset.0, original.0);
    assert_eq!(reset.1, 0);
    assert_eq!(journal.head("peer", other).await?, peer);
    assert_eq!(
        journal.acquire(SESSION, "other", 10).await,
        Err(Error::LeaseHeld)
    );
    let mut impostor = lease.clone();
    impostor.owner = "other".into();
    journal.release(&impostor).await?;
    assert_eq!(journal.head(SESSION, token).await?, reset);
    journal.release(&lease).await?;
    assert_eq!(
        journal.head(SESSION, token).await,
        Err(Error::StaleOwner {
            fencing_token: token
        })
    );
    let replacement = journal.acquire(SESSION, "other", 10).await?;
    assert!(replacement.fencing_token > other);
    assert_eq!(
        journal.head(SESSION, replacement.fencing_token).await?,
        reset
    );
    Ok(())
}

#[tokio::test]
async fn invalid_deadlines_rollback_and_unsigned_exhaustion_fail_closed() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let journal = Journal::create(&store, || 1).await?;
    for (owner, ttl) in [("", 10), (OWNER, 0), (OWNER, i64::MAX)] {
        assert!(matches!(
            journal.acquire(SESSION, owner, ttl).await,
            Err(Error::Backend(_))
        ));
    }
    store
        .execute(
            "UPDATE raep_journal_generation SET last_fence = ? WHERE singleton = 1",
            vec![encoded(u64::MAX - 1)],
        )
        .await
        .expect("penultimate fence");
    store
        .execute(
            "CREATE TRIGGER fail_lease BEFORE INSERT ON raep_journal_leases
         BEGIN SELECT RAISE(ABORT, 'lease fixture'); END",
            vec![],
        )
        .await
        .expect("fail after allocation");
    assert!(matches!(
        journal.acquire(SESSION, OWNER, 10).await,
        Err(Error::Backend(_))
    ));
    store
        .execute("DROP TRIGGER fail_lease", vec![])
        .await
        .expect("restore");
    let last = journal.acquire(SESSION, OWNER, 10).await?;
    assert_eq!(last.fencing_token, u64::MAX);
    assert_eq!(journal.acquire(SESSION, OWNER, 10).await?, last);
    assert!(matches!(
        journal.acquire("other", OWNER, 10).await,
        Err(Error::Integrity(_))
    ));
    journal.release(&last).await?;
    assert!(matches!(
        journal.acquire(SESSION, OWNER, 10).await,
        Err(Error::Integrity(_))
    ));
    Ok(())
}
