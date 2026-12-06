
use super::*;
use norte_code_wire::SessionTitleSource;

fn info(updated_at: Option<&str>, created_at: &str) -> norte_code_wire::SessionInfo {
    norte_code_wire::SessionInfo {
        session: norte_code_wire::SessionKey::new("session-1"),
        title: None,
        title_source: SessionTitleSource::User,
        reasoning: None,
        provider: None,
        model: None,
        created_at: Some(created_at.to_owned()),
        updated_at: updated_at.map(str::to_owned),
        last_activity_at: None,
        turn_count: None,
        phase: norte_code_wire::Phase::Idle,
        parent: None,
        archived: false,
    }
}

#[test]
fn sessions_list_by_most_recently_updated() {
    let mut sessions = vec![
        info(Some("2026-11-01T00:00:00Z"), "2026-11-05T00:00:00Z"),
        info(Some("2026-11-14T00:00:00Z"), "2026-11-05T00:00:00Z"),
        info(None, "2026-11-03T00:00:00Z"),
    ];
    by_recent_first(&mut sessions);
    let order: Vec<_> = sessions
        .iter()
        .map(|session| {
            session
                .updated_at
                .clone()
                .unwrap_or_else(|| session.created_at.clone().expect("created"))
        })
        .collect();

    assert_eq!(
        order,
        vec![
            "2026-11-14T00:00:00Z".to_owned(),
            "2026-11-03T00:00:00Z".to_owned(),
            "2026-11-01T00:00:00Z".to_owned(),
        ]
    );
}
