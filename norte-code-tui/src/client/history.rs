//! Session-scoped first and older pages use the same transport contract.
use super::UserInputPart;
use super::{Arc, ClientError, ClientEvent, RestClient, Sender, SessionKey};
/// Fetch the session's history; best effort, failure is reported.
pub(super) async fn fetch_history(
    api: &Arc<RestClient>,
    session: &str,
    events: &Sender<ClientEvent>,
) {
    let target = SessionKey::new(session);
    match api.history_before(session, None).await {
        Ok(items) => {
            let _ = events
                .send(ClientEvent::History(items).for_session(&target))
                .await;
        }
        Err(error) => {
            let _ = events
                .send(
                    ClientEvent::HistoryFailed {
                        reason: ClientError::history(error),
                    }
                    .for_session(&target),
                )
                .await;
        }
    }
}

/// Fetch the page of history before a turn; best effort, failure is reported.
pub(super) async fn fetch_older_history(
    api: &Arc<RestClient>,
    session: &SessionKey,
    query: crate::history_paging::HistoryQuery,
    events: &Sender<ClientEvent>,
) {
    let result = api
        .history_before(session.as_str(), Some(&query.before))
        .await
        .map_err(ClientError::history);
    let _ = events
        .send(ClientEvent::OlderHistory { query, result }.for_session(session))
        .await;
}

/// Send a user message on the session's stream.
pub(super) async fn send_prompt(
    api: &Arc<RestClient>,
    events: &Sender<ClientEvent>,
    target: &SessionKey,
    ticket: u64,
    text: String,
    parts: Vec<UserInputPart>,
    queue_mode: String,
) {
    let content = (!parts.is_empty()).then_some(parts);
    match api
        .send_prompt(
            target.as_str(),
            (!text.is_empty()).then_some(text.as_str()),
            content,
            None,
            &queue_mode,
        )
        .await
    {
        Ok(id) => {
            let turn = crate::ui::parse_turn(Some(id.as_str()));
            let _ = events
                .send(ClientEvent::PromptReceipt { ticket, turn }.for_session(target))
                .await;
        }
        Err(error) => {
            let _ = events
                .send(
                    ClientEvent::SendFailed {
                        reason: ClientError::send_prompt(error),
                    }
                    .for_session(target),
                )
                .await;
        }
    }
}
