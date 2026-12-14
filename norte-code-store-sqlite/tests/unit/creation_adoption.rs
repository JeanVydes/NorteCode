use super::*;

#[tokio::test]
async fn explicit_copy_adoption_preserves_history_and_enables_creation_once() -> Check {
    let root = directory()?;
    let path = root.join("copy.db");
    let db = SqliteStore::open_for_host(&path).await?;
    let (s, g) = candidate("history");
    let head = g.head;
    db.commit(g).await?;
    db.save_session(&s).await?;
    let before = db.history(head).await?;
    drop(db);
    assert!(SqliteStore::adopt_pre_journal_copy(&path).await.is_err());
    let db = SqliteStore::reopen_for_host(&path).await?;
    db.uploads().claim_session(&s.key, "owner").await?;
    db.db().execute_unprepared("CREATE TRIGGER abort_marker BEFORE INSERT ON settings BEGIN SELECT RAISE(ABORT,'fixture'); END").await?;
    drop(db);
    assert!(SqliteStore::adopt_pre_journal_copy(&path).await.is_err());
    let db = SqliteStore::reopen_for_host(&path).await?;
    assert_eq!(db.query_text("SELECT name FROM sqlite_schema WHERE name GLOB 'session_creation*' OR name GLOB 'raep_journal_*'").await, [] as [Vec<String>; 0]);
    db.db()
        .execute_unprepared("DROP TRIGGER abort_marker")
        .await?;
    drop(db);
    let db = SqliteStore::adopt_pre_journal_copy(&path).await?;
    db.verify_session_creation().await?;
    let (new, graph) = candidate("new");
    assert!(matches!(
        db.create_owned_session(&identity(), &new, graph).await?,
        Outcome::Created
    ));
    drop(db);
    assert!(SqliteStore::adopt_pre_journal_copy(&path).await.is_err());
    let db = SqliteStore::reopen_for_host(&path).await?;
    drop(db.open_session_journal(POLICY).await?);
    db.verify_session_creation().await?;
    assert_eq!(db.history(head).await?, before);
    assert_eq!(db.sessions().await?.len(), 2);
    assert_eq!(
        db.uploads().session_owner(&s.key).await?.as_deref(),
        Some("owner")
    );
    drop(db);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn copy_adoption_refuses_a_partial_receipt_namespace() -> Check {
    let root = directory()?;
    let path = root.join("copy.db");
    let db = SqliteStore::create_for_host(&path).await?;
    drop(db);
    assert!(SqliteStore::adopt_pre_journal_copy(&path).await.is_err());
    let db = SqliteStore::reopen_for_host(&path).await?;
    assert!(db.open_session_journal(POLICY).await.is_err());
    drop(db);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn offline_copy_keeps_committed_turn_but_starts_an_empty_stream() -> Check {
    let root = directory()?;
    let source = root.join("source.db");
    let copy = root.join("copy.db");
    let db = SqliteStore::open_for_host(&source).await?;
    let (session, mut graph) = candidate("history");
    let user = Node::message(Message::user("pregunta"), graph.head);
    let reply = Node::message(Message::assistant("respuesta"), Some(user.id));
    graph.head = Some(reply.id);
    graph.turn = 1;
    graph.nodes.extend([user, reply]);
    let nodes = graph.nodes.clone();
    let committed = db.commit(graph).await?;
    db.save_session(&session).await?;
    db.uploads().claim_session(&session.key, "owner").await?;
    let history = db.history(committed.head).await?;
    assert_eq!(history.len(), 3);

    // Historically ACK was checked in memory, not a stored receipt. Include
    // an ACK-shaped opaque sentinel as well as a nonzero legacy sequence:
    // neither has authority to establish a cursor or restore an execution.
    db.db()
        .execute_unprepared(
            r#"CREATE TABLE replay_frames (
        session_id TEXT NOT NULL, seq INTEGER, frame TEXT NOT NULL);
        INSERT INTO replay_frames VALUES
        ('history', 73, '{"seq":73,"payload":{"content":"not transcript"}}'),
        ('history', NULL, '{"type":"ack","payload":{"last_seq":73}}')"#,
        )
        .await?;
    let rows = "SELECT session_id,coalesce(seq,-1),frame FROM replay_frames ORDER BY rowid";
    let frames = db.query_text(rows).await;
    assert_eq!(frames.len(), 2);
    // Single writer, no concurrent readers. Require a successful checkpoint
    // before copying a closed fixture without sidecars.
    let checkpoint = db
        .db()
        .query_one_raw(sql("PRAGMA wal_checkpoint(TRUNCATE)", []))
        .await?
        .ok_or("missing checkpoint")?;
    assert_eq!(checkpoint.try_get_by_index::<i64>(0)?, 0);
    drop(db);
    let original = fs::read(&source)?;
    fs::copy(&source, &copy)?;
    fs::File::create_new(root.join("copy.db.host.lock"))?;
    drop(SqliteStore::adopt_pre_journal_copy(&copy).await?);
    let db = SqliteStore::reopen_for_host(&copy).await?;
    let journal = db.open_session_journal(POLICY).await?;
    let lease = journal.acquire(&session.key, "test", 60_000).await?;
    let recovered = journal
        .recover(&session.key, 4, 65_536, 4, lease.fencing_token)
        .await?;
    assert_eq!(recovered.high_water, 0);
    assert_eq!(recovered.entries, [] as [raep_ports::JournalEntry; 0]);
    assert_eq!(
        recovered.pending_submissions,
        [] as [raep_ports::PendingSubmission; 0]
    );
    assert_eq!(
        recovered.pending_executions,
        [] as [raep_ports::PendingExecution; 0]
    );
    journal.release(&lease).await?;
    assert_eq!(db.query_text(rows).await, frames);
    assert_eq!(db.load(session.norte).await?, committed);
    assert_eq!(db.history(committed.head).await?, history);
    for node in nodes {
        assert_eq!(db.node(node.id).await?, node);
    }
    assert_eq!(db.sessions().await?, vec![session]);
    assert_eq!(fs::read(&source)?, original);
    drop((journal, db));
    fs::remove_dir_all(root)?;
    Ok(())
}
