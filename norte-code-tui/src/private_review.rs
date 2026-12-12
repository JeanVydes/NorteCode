//! Ephemeral local controller UI. This channel is never a transcript item, cache, or RAEP event.
use crate::{
    client::ClientEvent,
    ui_model::{Tab, UiModel},
};
use crossterm::event::{Event, KeyCode, KeyEventKind};
use norte_code_client::{ApprovalReview, ClientError, EventStream, RemoteClient};
use norte_code_wire::{
    SessionKey,
    approval::{Decision, Invocation},
};
use raep_types::AttachMode;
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
                    .open_events_with_mode(key.as_str(), Some(AttachMode::Observer), Some(false))
                    .await
                    .map(|s| (s, None));
            }
        }
    }
    let open = client
        .open_events_with_mode(key.as_str(), Some(AttachMode::Controller), Some(take))
        .await;
    let stream = match open {
        Err(e) if !take && e.is_session_busy() => {
            client
                .open_events_with_mode(key.as_str(), Some(AttachMode::Observer), Some(false))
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
    row: Arc<Invocation>,
    answer: Arc<Mutex<Option<oneshot::Sender<bool>>>>,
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
                    row: Arc::new(row),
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

pub(crate) struct Page {
    request: Pending,
    text: Vec<String>,
    offset: usize,
    step: Cell<usize>,
    end: Cell<bool>,
    confirm: bool,
}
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
        && active.is_none_or(|turn| turn == p.row.turn)
        && state
            .last_finished_turn
            .is_none_or(|turn| turn < p.row.turn)
        && m.session().key.as_ref() == Some(&p.session)
        && m.session().control_mode == Some(AttachMode::Controller)
        && p.alive()
}
pub(crate) fn admit(m: &mut UiModel, p: Pending) -> bool {
    if !context(m, &p) || m.review.is_some() {
        p.answer(false);
        return false;
    }
    let r = &p.row;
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
    m.review = Some(Page {
        request: p,
        text: lines,
        offset: 0,
        step: Cell::new(0),
        end: Cell::new(false),
        confirm: false,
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
impl Page {
    pub(crate) fn draw(&self, f: &mut ratatui::Frame<'_>) {
        use ratatui::widgets::{Clear, Paragraph};
        let area = f.area();
        f.render_widget(Clear, area);
        let w = usize::from(area.width).max(1);
        let h = usize::from(area.height);
        let rows: Vec<_> = self
            .text
            .iter()
            .flat_map(|l| {
                l.as_bytes()
                    .chunks(w)
                    .filter_map(|s| std::str::from_utf8(s).ok())
            })
            .collect();
        let count = h.saturating_sub(2);
        self.step.set(count);
        self.end
            .set(w >= 25 && count > 0 && self.offset.saturating_add(count) >= rows.len());
        let hint = if self.confirm {
            "F10: confirm allow once | F9: deny"
        } else if self.end.get() {
            "F8: review allow | F9: deny"
        } else {
            "PgDn: more | F9: deny"
        };
        let mut draw = vec!["PRIVATE TOOL REVIEW", hint];
        draw.extend(rows.into_iter().skip(self.offset).take(count));
        f.render_widget(Paragraph::new(draw.join("\n")), area);
    }
}
pub(crate) fn handle(m: &mut UiModel, e: &Event) -> bool {
    match e {
        Event::FocusLost => m.terminal_focused = false,
        Event::FocusGained => m.terminal_focused = true,
        _ => {}
    }
    if expire(m) {
        return true;
    }
    let Some(p) = &mut m.review else { return false };
    let decision = match e {
        Event::Resize(..) => {
            p.offset = 0;
            p.confirm = false;
            p.end.set(false);
            None
        }
        Event::Key(k) if k.kind == KeyEventKind::Press => match k.code {
            KeyCode::F(9) | KeyCode::Esc => Some(false),
            KeyCode::F(10) if p.end.get() && p.confirm => Some(true),
            KeyCode::F(8) if p.end.get() => {
                p.confirm = true;
                None
            }
            KeyCode::PageDown if !p.end.get() => {
                p.offset = p.offset.saturating_add(p.step.replace(0));
                None
            }
            KeyCode::PageUp => {
                p.confirm = false;
                p.end.set(false);
                p.offset = p.offset.saturating_sub(p.step.get());
                None
            }
            _ => None,
        },
        _ => None,
    };
    if let Some(answer) = decision
        && let Some(p) = m.review.take()
    {
        p.request.answer(answer);
    }
    true
}

#[cfg(test)]
#[path = "../tests/unit/private_review.rs"]
mod tests;
