//! Only disposable databases. No discovery, service startup, or provider.
use super::*;
use crate::SESSION_JOURNAL_POLICY as POLICY;
use norte::{Message, SessionId};
use norte_code_core::{
    Node, Store, directory::SessionDirectory, session_stats::StoredStats, uploads::UploadIndex,
};
use norte_code_wire::{Phase, SessionTitleSource};
use std::{fs, path::PathBuf};

type Check = Result<(), Box<dyn std::error::Error>>;

fn directory() -> std::io::Result<PathBuf> {
    let root = std::env::temp_dir()
        .canonicalize()?
        .join(format!("nc-create-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root)?;
    Ok(root)
}

fn identity() -> SessionCreation {
    SessionCreation {
        issuer: "owner".into(),
        profile: "agent".into(),
        invocation: "attempt".into(),
        fingerprint: [3; 32],
    }
}

fn candidate(key: &str) -> (StoredSession, Commit) {
    let root = Node::message(Message::system("instructions"), None);
    let graph = Commit {
        session_id: SessionId::new(),
        expected_version: None,
        head: Some(root.id),
        nodes: vec![root],
        phase: Phase::Idle,
        turn: 0,
        metadata: None,
    };
    let session = StoredSession {
        key: key.into(),
        norte: graph.session_id,
        title: None,
        title_source: SessionTitleSource::User,
        provider: "provider".into(),
        model: "model".into(),
        created_at: chrono::Utc::now(),
        phase: Phase::Idle,
        stats: Some(StoredStats {
            agent_profile: Some("agent".into()),
            ..Default::default()
        }),
        denied_tools: vec![],
        allowed_tools: vec![],
        compacted_from: None,
        workdir: None,
    };
    (session, graph)
}

#[tokio::test]
async fn concurrent_create_reopens_exact_owner_and_never_resurrects_deleted_session() -> Check {
    let root = directory()?;
    let path = root.join("sessions.db");
    let db = SqliteStore::create_for_host(&path).await?;
    assert!(db.verify_session_creation().await.is_err());
    drop(db.initialize_session_journal(POLICY).await?);
    db.verify_session_creation().await?;
    let mut id = identity();
    let (a, ga) = candidate("a");
    let (b, gb) = candidate("b");
    let (first, second) = tokio::join!(
        db.create_owned_session(&id, &a, ga),
        db.create_owned_session(&id, &b, gb)
    );
    let (winner, loser) = match (first?, second?) {
        (Outcome::Created, Outcome::Existing(key)) if key.as_str() == "a" => (&a, &b),
        (Outcome::Existing(key), Outcome::Created) if key.as_str() == "b" => (&b, &a),
        _ => return Err("expected one original and one replay".into()),
    };
    assert!(db.load(loser.norte).await.is_err());
    assert_eq!(db.sessions().await?.len(), 1);
    drop(db);
    assert!(SqliteStore::create_for_host(&path).await.is_err());
    let db = SqliteStore::reopen_for_host(&path).await?;
    drop(db.open_session_journal(POLICY).await?);
    db.verify_session_creation().await?;
    assert_eq!(
        db.uploads().session_owner(&winner.key).await?.as_deref(),
        Some("owner")
    );
    let retry = async |identity: &SessionCreation| {
        let (s, g) = candidate("never-inserted");
        db.create_owned_session(identity, &s, g).await
    };
    assert!(matches!(retry(&id).await?, Outcome::Existing(key) if key.as_str() == winner.key));
    id.fingerprint = [4; 32];
    assert!(matches!(retry(&id).await, Err(Error::Conflict)));
    db.delete_session(&winner.key).await?;
    assert!(matches!(
        retry(&identity()).await,
        Err(Error::OutcomeUnknown)
    ));
    assert_eq!(db.sessions().await?, [] as [StoredSession; 0]);
    drop(db);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn failed_receipt_insert_rolls_back_graph_owner_and_directory() -> Check {
    let root = directory()?;
    let db = SqliteStore::create_for_host(root.join("sessions.db")).await?;
    drop(db.initialize_session_journal(POLICY).await?);
    db.db().execute_unprepared("CREATE TRIGGER fail_receipt BEFORE INSERT ON session_creations_v1 BEGIN SELECT RAISE(ABORT,'fixture'); END").await?;
    let (s, g) = candidate("candidate");
    let head = g.head.ok_or("missing root")?;
    assert!(matches!(
        db.create_owned_session(&identity(), &s, g).await,
        Err(Error::OutcomeUnknown)
    ));
    assert_eq!(db.sessions().await?, [] as [StoredSession; 0]);
    assert!(db.uploads().session_owners().await?.is_empty());
    assert!(db.load(s.norte).await.is_err());
    assert!(db.node(head).await.is_err());
    db.db()
        .execute_unprepared("DROP TRIGGER fail_receipt")
        .await?;
    let (s, g) = candidate("candidate");
    assert!(matches!(
        db.create_owned_session(&identity(), &s, g).await?,
        Outcome::Created
    ));
    drop(db);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn explicit_journal_initialization_preserves_existing_history_without_enabling_create()
-> Check {
    let root = directory()?;
    let path = root.join("sessions.db");
    let db = SqliteStore::open_for_host(&path).await?;
    let (s, g) = candidate("history");
    let head = g.head;
    db.commit(g).await?;
    db.save_session(&s).await?;
    db.uploads().claim_session(&s.key, "owner").await?;
    db.db()
        .execute_unprepared(
            "CREATE TABLE replay_frames(frame TEXT); INSERT INTO replay_frames VALUES('opaque')",
        )
        .await?;
    let before = db.history(head).await?;
    drop(db);
    let db = SqliteStore::reopen_for_host(&path).await?;
    assert!(db.open_session_journal(POLICY).await.is_err());
    assert_eq!(db.sessions().await?, vec![s.clone()]);
    assert_eq!(
        db.uploads().session_owner(&s.key).await?.as_deref(),
        Some("owner")
    );
    drop(db.initialize_session_journal(POLICY).await?);
    assert!(db.verify_session_creation().await.is_err());
    assert_eq!(db.history(head).await?, before);
    assert_eq!(db.sessions().await?, vec![s]);
    assert_eq!(
        db.query_text("SELECT frame FROM replay_frames WHERE frame='opaque'")
            .await
            .len(),
        1
    );
    assert!(!db.session_journal_requires_reconciliation().await?);
    drop(db);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn fresh_creation_never_adopts_an_existing_directory_entry() -> Check {
    let root = directory()?;
    let path = root.join("sessions.db");
    for name in [
        "sessions.db",
        "sessions.db.host.lock",
        "sessions.db-wal",
        "sessions.uploads.db",
    ] {
        let existing = root.join(name);
        fs::write(&existing, b"preserve")?;
        assert!(SqliteStore::create_for_host(&path).await.is_err());
        assert_eq!(fs::read(&existing)?, b"preserve");
        assert_eq!(fs::read_dir(&root)?.count(), 1);
        fs::remove_file(existing)?;
    }
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn capacity_never_evicts_a_receipt_or_hides_an_owner_mismatch() -> Check {
    let root = directory()?;
    let db = SqliteStore::create_for_host(root.join("sessions.db"))
        .await?
        .with_session_creation_limits(SessionCreationLimits::new(1, 1).ok_or("limits")?);
    drop(db.initialize_session_journal(POLICY).await?);
    let id = identity();
    let (s, graph) = candidate("winner");
    assert!(matches!(
        db.create_owned_session(&id, &s, graph).await?,
        Outcome::Created
    ));
    let (other, graph) = candidate("next");
    let new = SessionCreation {
        invocation: "new".into(),
        ..identity()
    };
    assert!(matches!(
        db.create_owned_session(&new, &other, graph.clone()).await,
        Err(Error::Capacity)
    ));
    assert!(
        matches!(db.create_owned_session(&id, &other, graph.clone()).await?, Outcome::Existing(key) if key.as_str()=="winner")
    );
    db.db()
        .execute_unprepared("UPDATE raep_session_owners SET owner='different'")
        .await?;
    assert!(matches!(
        db.create_owned_session(&id, &other, graph).await,
        Err(Error::OutcomeUnknown)
    ));
    assert!(db.load(other.norte).await.is_err());
    drop(db);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[path = "creation_adoption.rs"]
mod adoption;
#[path = "creation_limits.rs"]
mod limits;
