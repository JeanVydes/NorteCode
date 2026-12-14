//! Ephemeral local controller UI. This channel is never a transcript item, cache, or RAEP event.
use crate::{
    client::ClientEvent,
    ui_model::{Tab, UiModel},
};
#[cfg(test)]
use crossterm::event::{Event, KeyCode, KeyEventKind};
use norte_code_client::{ApprovalReview, ClientError, EventStream, RemoteClient};
use norte_code_wire::ControlRole;
use norte_code_wire::{
    SessionKey,
    approval::{Decision, Invocation},
};
use std::{
    cell::Cell,
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc::Sender, oneshot};

pub(crate) async fn attachment(
    client: &RemoteClient,
    key: &SessionKey,
    opt: bool,
    take: bool,
) -> Result<(EventStream, Option<ApprovalReview>), ClientError> {
    if opt && !take {
        match client.open_review_controller(key.as_str()).await {
            Ok((s, r)) => return Ok((s, Some(r))),
            Err(_) => {
                return client
                    .open_events_with_mode(key.as_str(), Some(ControlRole::Observer), Some(false))
                    .await
                    .map(|s| (s, None));
            }
        }
    }
    let open = client
        .open_events_with_mode(key.as_str(), Some(ControlRole::Controller), Some(take))
        .await;
    let stream = match open {
        Err(e) if !take && e.is_session_busy() => {
            client
                .open_events_with_mode(key.as_str(), Some(ControlRole::Observer), Some(false))
                .await?
        }
        other => other?,
    };
    Ok((stream, None))
}

/// Redacted even when a debug view prints a local connection event.
#[derive(Clone)]
pub(crate) struct Pending {
    session: SessionKey,
    row: ReviewKind,
    answer: Arc<Mutex<Option<oneshot::Sender<bool>>>>,
}
#[derive(Clone)]
enum ReviewKind {
    Tool(Arc<Invocation>),
    Summary(Vec<String>),
}
impl fmt::Debug for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pending(private)")
    }
}
impl Pending {
    fn alive(&self) -> bool {
        self.answer
            .lock()
            .is_ok_and(|s| s.as_ref().is_some_and(|s| !s.is_closed()))
    }
    fn answer(&self, allow: bool) {
        if let Some(s) = self.answer.lock().ok().and_then(|mut s| s.take()) {
            let _ = s.send(allow);
        }
    }
}

pub(crate) async fn service(
    review: Option<ApprovalReview>,
    key: &SessionKey,
    events: &Sender<ClientEvent>,
) {
    let Some(review) = review else {
        return std::future::pending().await;
    };
    tokio::select! {
        () = crate::private_actions::serve(&review,key,events) => {},
        () = approvals(&review,key,events) => {},
    }
}

async fn approvals(review: &ApprovalReview, key: &SessionKey, events: &Sender<ClientEvent>) {
    loop {
        let Ok(mut rows) = review.pending().await else {
            return;
        };
        if !rows.is_empty() {
            let row = rows.remove(0);
            let id = row.id.clone();
            let (tx, mut rx) = oneshot::channel();
            if events
                .send(ClientEvent::PrivateReview(Pending {
                    session: key.clone(),
                    row: ReviewKind::Tool(Arc::new(row)),
                    answer: Arc::new(Mutex::new(Some(tx))),
                }))
                .await
                .is_err()
            {
                return;
            }
            loop {
                tokio::select! {
                    answer=&mut rx=>{
                        if let Ok(allow)=answer {let _=review.decide(&id,Decision{allow}).await;}
                        break;
                    }
                    ()=tokio::time::sleep(Duration::from_millis(350))=>{
                       match review.pending().await{Ok(l) if l.iter().any(|r|r.id==id)=>{},Ok(_)=>break,Err(_)=>return}
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
}

mod page;
pub(crate) use page::{Page, handle};
fn sanitize(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_graphic() || c == ' ' {
            out.push(c);
        } else {
            out.extend(c.escape_unicode());
        }
    }
    out
}
fn context(m: &UiModel, p: &Pending) -> bool {
    let state = m.session();
    let active = state.active_runtime_turn;
    m.terminal_focused
        && m.tab == Tab::Chat
        && match &p.row {
            ReviewKind::Tool(row) => {
                active.is_none_or(|turn| turn == row.turn)
                    && state.last_finished_turn.is_none_or(|turn| turn < row.turn)
            }
            ReviewKind::Summary(_) => active.is_none(),
        }
        && m.session().key.as_ref() == Some(&p.session)
        && m.session().control_mode == Some(ControlRole::Controller)
        && p.alive()
}
pub(crate) fn admit(m: &mut UiModel, p: Pending) -> bool {
    if !context(m, &p) || m.review.is_some() {
        p.answer(false);
        return false;
    }
    let lines = match &p.row {
        ReviewKind::Summary(lines) => {
            std::iter::once(format!("Session: {}", sanitize(p.session.as_str())))
                .chain(lines.iter().map(|s| sanitize(s)))
                .collect()
        }
        ReviewKind::Tool(r) => {
            let mut lines = vec![
                format!(
                    "Session: {} | turn {} | call {}",
                    sanitize(p.session.as_str()),
                    r.turn,
                    r.call
                ),
                format!(
                    "Tool: {} | identity: {}",
                    sanitize(&r.name),
                    sanitize(&r.identity)
                ),
                format!(
                    "Revision: {} | resource: {}",
                    r.config_revision,
                    r.resource_generation
                        .as_deref()
                        .map_or_else(|| "none".into(), sanitize)
                ),
                format!("Approval: {}", r.id),
                "Exact arguments:".into(),
            ];
            if let Ok(text) = serde_json::to_string_pretty(&r.arguments) {
                lines.extend(text.lines().map(sanitize));
            } else {
                p.answer(false);
                return false;
            }
            lines
        }
    };
    m.review = Some(Page {
        request: p,
        text: lines,
        offset: 0,
        step: Cell::new(0),
        end: Cell::new(false),
        confirm: false,
        armed_drawn: Cell::new(false),
        quiet: false,
    });
    true
}
pub(crate) fn expire(m: &mut UiModel) -> bool {
    if m.review.as_ref().is_some_and(|p| !context(m, &p.request)) {
        if let Some(p) = m.review.take() {
            p.request.answer(false);
        }
        return true;
    }
    false
}
/// The review object (and raw challenge) never leaves the attachment worker.
pub(crate) async fn summary(
    review: &ApprovalReview,
    key: &SessionKey,
    events: &Sender<ClientEvent>,
    action: &str,
    source: &str,
    total: u64,
    output: u64,
) -> Result<String, ClientError> {
    let quote = review.offer_summary(action, source, total, output).await?;
    let (tx, rx) = oneshot::channel();
    let pending = Pending {
        session: key.clone(),
        row: ReviewKind::Summary(quote.details()),
        answer: Arc::new(Mutex::new(Some(tx))),
    };
    if events
        .send(ClientEvent::PrivateReview(pending))
        .await
        .is_err()
    {
        return Ok("Summary review closed; not confirmed.".into());
    }
    if matches!(
        tokio::time::timeout(quote.remaining(), rx).await,
        Ok(Ok(true))
    ) {
        let ticket = quote.confirm().await?;
        Ok(format!("Candidate queued: {ticket}. Not applied."))
    } else {
        Ok("Summary review closed; not confirmed.".into())
    }
}

#[cfg(test)]
#[path = "../tests/unit/private_review.rs"]
mod tests;
