//! Exhaust the live reader budget using only managed Create and real RAEP clients.
//! This checks post-terminal reclamation, not recovery of an in-flight effect.
use super::super::consumer::window_exchange;
use super::{Endpoint, Result, ScriptedModel, SessionId, TOKEN, TURNS};
use norte_code_client::prompt::{Binding, open_session};
use norte_code_core::{directory::SessionDirectory, uploads::UploadIndex};
use norte_code_store_sqlite::SqliteStore;
use std::path::Path;

pub(super) async fn run(origin: &str) -> Result<SessionId> {
    let endpoint = Endpoint::new(origin, TOKEN)?;
    let session = open_session(&endpoint, Binding::HttpSse, None, None).await?;
    window_exchange(&endpoint, &session, TURNS).await?;
    Ok(session)
}

pub(super) async fn verify(base: &Path, session: &SessionId, model: &ScriptedModel) -> Result<()> {
    let title_prompt = include_str!("../../../../norte-code-prompts/prompts/session_title.md");
    let mut prompts = Vec::new();
    let mut titles = 0usize;
    for request in &model.requests() {
        let input = request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == norte::Role::User)
            .ok_or("missing user input")?
            .text();
        if request
            .messages
            .iter()
            .any(|m| m.role == norte::Role::System && m.text().trim() == title_prompt.trim())
        {
            assert_eq!(
                input,
                "<first_user_message>\nwindow-0\n</first_user_message>"
            );
            titles = titles.saturating_add(1);
        } else {
            prompts.push(input);
        }
    }
    assert_eq!(titles, 1);
    assert_eq!(
        prompts,
        (0..TURNS)
            .map(|n| format!("window-{n}"))
            .collect::<Vec<_>>()
    );
    let store = SqliteStore::reopen_for_host(base.join("norte-code/sessions.db")).await?;
    store.open_session_journal(crate::local::JOURNAL).await?;
    assert!(!store.session_journal_requires_reconciliation().await?);
    assert_eq!(
        store
            .uploads()
            .session_owner(session.as_str())
            .await?
            .as_deref(),
        Some("test-owner")
    );
    let sessions = store.sessions().await?;
    let [row] = sessions.as_slice() else {
        return Err("expected one managed root".into());
    };
    assert_eq!(row.key, session.as_str());
    let stats = row.stats.as_ref().ok_or("missing managed session stats")?;
    assert_eq!(stats.turn_boundaries.len(), TURNS);
    assert_eq!(stats.pending_terminal_turn, None);
    Ok(())
}
