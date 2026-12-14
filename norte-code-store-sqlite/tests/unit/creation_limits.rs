use super::*;

#[tokio::test]
async fn issuer_quota_spans_profiles_and_reopen_can_raise_both_limits() -> Check {
    for (issuer, total) in [(0, 1), (2, 1), (1, 1_000_001)] {
        assert!(SessionCreationLimits::new(issuer, total).is_none());
    }
    let root = directory()?;
    let path = root.join("sessions.db");
    let db = SqliteStore::create_for_host(&path)
        .await?
        .with_session_creation_limits(SessionCreationLimits::new(1, 2).ok_or("limits")?);
    drop(db.initialize_session_journal(POLICY).await?);
    let create = async |db: &SqliteStore, issuer: &str, profile: &str, key: &str| {
        let id = SessionCreation {
            issuer: issuer.into(),
            profile: profile.into(),
            ..identity()
        };
        let (mut s, graph) = candidate(key);
        s.stats.as_mut().ok_or(Error::Denied)?.agent_profile = Some(profile.into());
        db.create_owned_session(&id, &s, graph).await
    };
    assert!(matches!(
        create(&db, "a", "one", "first").await?,
        Outcome::Created
    ));
    db.delete_session("first").await?;
    assert!(matches!(
        create(&db, "a", "two", "next").await,
        Err(Error::Capacity)
    ));
    assert!(matches!(
        create(&db, "b", "one", "second").await?,
        Outcome::Created
    ));
    assert!(matches!(
        create(&db, "c", "one", "third").await,
        Err(Error::Capacity)
    ));
    assert!(
        matches!(create(&db,"b","one","retry").await?, Outcome::Existing(key) if key.as_str()=="second")
    );
    drop(db);
    let db = SqliteStore::reopen_for_host(&path)
        .await?
        .with_session_creation_limits(SessionCreationLimits::new(2, 4).ok_or("limits")?);
    drop(db.open_session_journal(POLICY).await?);
    assert!(matches!(
        create(&db, "a", "one", "first").await,
        Err(Error::OutcomeUnknown)
    ));
    assert!(matches!(
        create(&db, "a", "two", "next").await?,
        Outcome::Created
    ));
    assert!(matches!(
        create(&db, "c", "one", "third").await?,
        Outcome::Created
    ));
    drop(db);
    fs::remove_dir_all(root)?;
    Ok(())
}
