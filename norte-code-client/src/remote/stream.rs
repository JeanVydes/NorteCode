use futures_util::stream;
use norte_code_wire::{ClientRequest, ServerEvent};
use raep_types::{Ack, Envelope, FrameType, StandardFrameType, TurnId, UserInput};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{oneshot, watch};

use super::{RemoteClient, SessionCache};
use crate::agent::EventStream;
use crate::decode::{percent_encode, timestamp_millis};
use crate::error::ClientError;
use crate::frame::CommandResponseBody;
use crate::sse::{SeqStep, SseFrame, seq_step, take_sse_frames};

type CommandOutcome = oneshot::Receiver<Result<(), ClientError>>;

const ACK_INTERVAL: Duration = Duration::from_millis(250);
const ACK_TIMEOUT: Duration = Duration::from_secs(5);

/// The caller metadata a prompt carries (RFC 12.4): opaque to the model.
#[derive(serde::Serialize)]
struct ClientMetadata {
    client_id: &'static str,
}

/// The pieces the event reader takes from the client.
struct EventReader {
    http: reqwest::Client,
    ack_url: String,
    ack_token: Option<HeaderValue>,
    session_seq: Arc<Mutex<SessionCache<u64>>>,
    recovery_seq: Arc<Mutex<SessionCache<u64>>>,
    attached_sessions: Arc<Mutex<HashSet<String>>>,
    client_id: String,
}

impl RemoteClient {
    pub(crate) fn events_url(&self, session_id: &str) -> String {
        format!(
            "{}/raep/v1/sessions/{}/events?agent_id={}",
            self.base_url,
            percent_encode(session_id),
            percent_encode(&self.agent_for_session(session_id))
        )
    }

    /// Submits one `UserInput` frame while reading its live event stream.
    pub(crate) async fn submit_user_input_streaming(
        &self,
        session: &str,
        text: &str,
        queue_policy: raep_types::QueuePolicy,
    ) -> Result<EventStream, ClientError> {
        self.ensure_attached(session).await?;
        let payload = serde_json::to_value(UserInput {
            prompt: Some(text.to_owned()),
            queue_policy: Some(queue_policy),
            // Caller metadata (RFC 12.4): opaque to the model, stored with
            // the turn. The CLI sends only which client it is.
            metadata: Some(
                serde_json::to_value(ClientMetadata { client_id: "cli" }).unwrap_or_default(),
            ),
            ..UserInput::default()
        })
        .map_err(|error| ClientError::new(format!("serialize prompt: {error}")))?;
        let mut frame = Envelope::new(
            FrameType::Standard(StandardFrameType::UserInput),
            payload,
            timestamp_millis(),
        );
        frame.session_id = session.to_owned();
        frame.turn_id = Some(TurnId::generate());
        self.submit_streaming_frame(session, frame).await
    }

    pub(crate) async fn submit_streaming(
        &self,
        session_id: &str,
        request: ClientRequest,
    ) -> Result<EventStream, ClientError> {
        let command_body = Envelope::new(
            FrameType::Extension("norte_code.command".to_owned()),
            serde_json::to_value(request)
                .map_err(|error| ClientError::new(format!("serialize request: {error}")))?,
            timestamp_millis(),
        );
        self.submit_streaming_frame(session_id, command_body).await
    }

    /// Opens the event stream of a session and keeps it open.
    ///
    /// The stream is the attachment: the host binds the session to it when it
    /// opens, and releases it when the stream closes. A client that keeps one
    /// stream per session therefore sees every event of that session, whether
    /// a turn is running or not.
    pub(crate) async fn open_events_of(
        &self,
        session_id: &str,
    ) -> Result<EventStream, ClientError> {
        self.open_events_with_mode(session_id, None, None).await
    }

    /// Opens the session stream with an explicit controller/observer request.
    /// `takeover=true` transfers control from any existing controller.
    ///
    /// # Errors
    /// Returns the error the stream request reported.
    pub async fn open_events_with_mode(
        &self,
        session_id: &str,
        mode: Option<raep_types::AttachMode>,
        takeover: Option<bool>,
    ) -> Result<EventStream, ClientError> {
        let response = self.event_bytes(session_id, mode, takeover).await?;
        Ok(Box::pin(EventReader::read(
            self.reader(session_id),
            session_id.to_owned(),
            response,
            None,
        )))
    }

    async fn submit_streaming_frame(
        &self,
        session_id: &str,
        command_body: Envelope<Value>,
    ) -> Result<EventStream, ClientError> {
        let response = self.event_bytes(session_id, None, None).await?;
        let command_url = self.command_url(session_id);
        let mut command_headers = HeaderMap::new();
        if let Some(token) = &self.bearer_token {
            command_headers.insert(AUTHORIZATION, token.clone());
        }
        self.add_client_id_header(&mut command_headers);
        let (command_result_task, command_result) = oneshot::channel();
        let http_for_command = self.http.clone();
        let headers_for_command = command_headers.clone();
        tokio::spawn(async move {
            let outcome = async {
                let response = http_for_command
                    .post(command_url)
                    .headers(headers_for_command)
                    .json(&command_body)
                    .send()
                    .await
                    .map_err(|error| ClientError::new(format!("RAEP command failed: {error}")))?;
                if !response.status().is_success() {
                    let status = response.status();
                    let body: CommandResponseBody =
                        response.json().await.unwrap_or(CommandResponseBody {
                            events: Vec::new(),
                            error: None,
                        });
                    return Err(ClientError::new(format!(
                        "RAEP command returned HTTP {status}: {}",
                        body.error_message()
                    )));
                }
                Ok(())
            }
            .await;
            let _ = command_result_task.send(outcome);
        });
        Ok(Box::pin(EventReader::read(
            self.reader(session_id),
            session_id.to_owned(),
            response,
            Some(command_result),
        )))
    }

    /// The pieces the reader of an open stream needs.
    fn reader(&self, session_id: &str) -> EventReader {
        EventReader {
            http: self.http.clone(),
            ack_url: self.command_url(session_id),
            ack_token: self.bearer_token.clone(),
            session_seq: Arc::clone(&self.session_seq),
            recovery_seq: Arc::clone(&self.recovery_seq),
            attached_sessions: Arc::clone(&self.attached_sessions),
            client_id: self.client_id.clone(),
        }
    }

    async fn event_bytes(
        &self,
        session_id: &str,
        mode: Option<raep_types::AttachMode>,
        takeover: Option<bool>,
    ) -> Result<reqwest::Response, ClientError> {
        let mut headers = HeaderMap::new();
        // The host answers 406 to a stream request that does not ask for one.
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        if let Some(token) = &self.bearer_token {
            headers.insert(AUTHORIZATION, token.clone());
        }
        self.add_client_id_header(&mut headers);
        if let Some(seq) = self.last_seq(session_id) {
            headers.insert(
                HeaderName::from_static("last-event-id"),
                HeaderValue::from_str(&seq.to_string())
                    .map_err(|error| ClientError::new(format!("invalid cursor: {error}")))?,
            );
        }
        let response = self
            .http
            .get(self.events_url_with_mode(session_id, mode, takeover))
            .headers(headers)
            .send()
            .await
            .map_err(|error| ClientError::new(format!("RAEP event stream failed: {error}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response
                .text()
                .await
                .map_err(|error| {
                    ClientError::new(format!(
                        "RAEP event stream returned HTTP {status}; could not read error response: {error}"
                    ))
                })?;
            let detail = serde_json::from_str::<raep_types::Envelope<Value>>(&body)
                .ok()
                .and_then(|frame| {
                    frame
                        .payload
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or(body);
            return Err(ClientError::new(format!(
                "RAEP event stream returned HTTP {status}: {detail}"
            )));
        }
        self.attached_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_owned());
        Ok(response)
    }

    fn events_url_with_mode(
        &self,
        session_id: &str,
        mode: Option<raep_types::AttachMode>,
        takeover: Option<bool>,
    ) -> String {
        use std::fmt::Write as _;
        let mut url = self.events_url(session_id);
        if let Some(mode) = mode {
            let value = match mode {
                raep_types::AttachMode::Controller => "controller",
                raep_types::AttachMode::Observer => "observer",
            };
            let _ = write!(url, "&mode={value}");
        }
        if let Some(takeover) = takeover {
            let _ = write!(url, "&takeover={takeover}");
        }
        let _ = write!(url, "&client_id={}", percent_encode(&self.client_id));
        url
    }
}

impl EventReader {
    fn read(
        self,
        session_id: String,
        response: reqwest::Response,
        command_result: Option<CommandOutcome>,
    ) -> impl futures_util::Stream<Item = ServerEvent> + Send {
        let (ack, acknowledgements) = watch::channel(None);
        tokio::spawn(send_acks(
            self.http,
            self.ack_url,
            self.ack_token,
            self.client_id,
            acknowledgements,
        ));
        stream::unfold(
            ReaderState {
                response,
                buffer: Vec::new(),
                pending: VecDeque::new(),
                session: norte_code_wire::SessionKey::new(session_id),
                session_seq: self.session_seq,
                recovery_seq: self.recovery_seq,
                attached_sessions: self.attached_sessions,
                ack,
                command_result,
                finished: false,
                reported_gap: None,
            },
            |mut reader| async { reader.next_event().await.map(|event| (event, reader)) },
        )
    }
}

struct ReaderState {
    response: reqwest::Response,
    buffer: Vec<u8>,
    pending: VecDeque<SseFrame>,
    session: norte_code_wire::SessionKey,
    session_seq: Arc<Mutex<SessionCache<u64>>>,
    recovery_seq: Arc<Mutex<SessionCache<u64>>>,
    attached_sessions: Arc<Mutex<HashSet<String>>>,
    ack: watch::Sender<Option<u64>>,
    command_result: Option<CommandOutcome>,
    finished: bool,
    reported_gap: Option<u64>,
}

impl ReaderState {
    async fn next_event(&mut self) -> Option<ServerEvent> {
        while !self.finished {
            if let Some(mut frame) = self.pending.pop_front() {
                if let Some(reason) = frame.lost.take() {
                    // A frame the reader could not decode is not a frame that
                    // never arrived: say so, and say that a replay closes the
                    // hole, instead of continuing as if the stream were whole.
                    return Some(self.error_event(
                        norte_code_wire::ErrorCode::ReplayUnavailable,
                        format!(
                            "A stream frame was lost ({reason}); the session history needs to be reloaded."
                        ),
                    ));
                }
                if frame.attached && frame.seq.is_some_and(|seq| self.reset_if_restarted(seq)) {
                    frame.attached = false;
                    self.pending.push_front(frame);
                    return Some(self.error_event(
                        norte_code_wire::ErrorCode::ReplayUnavailable,
                        "The host reset its event sequence; the session history needs to be reloaded.".to_owned(),
                    ));
                }
                match frame.seq.map(|seq| self.apply_sequence(seq)) {
                    Some(SeqStep::Duplicate) => continue,
                    Some(SeqStep::Gap { .. }) if self.finished => return None,
                    Some(SeqStep::Gap { expected }) => {
                        self.reported_gap = frame.seq;
                        self.pending.push_front(frame);
                        return Some(self.error_event(
                            norte_code_wire::ErrorCode::ReplayUnavailable,
                            format!("Events starting at {expected} are no longer available; the session history needs to be reloaded."),
                        ));
                    }
                    Some(SeqStep::Apply) | None => {
                        if frame.event.is_some() {
                            return frame.event.map(|event| event.event);
                        }
                        continue;
                    }
                }
            }

            tokio::select! {
                result = wait_for_command(&mut self.command_result) => {
                    self.command_result = None;
                    if let Ok(Err(error)) = result {
                        self.finished = true;
                        return Some(self.error_event(norte_code_wire::ErrorCode::Internal, error.to_string()));
                    }
                }
                chunk = self.response.chunk() => {
                    let Ok(Some(chunk)) = chunk else {
                        self.finished = true;
                        return None;
                    };
                    self.buffer.extend_from_slice(&chunk);
                    self.pending.extend(take_sse_frames(&mut self.buffer));
                }
            }
        }
        None
    }

    fn reset_if_restarted(&self, seq: u64) -> bool {
        let session = self.session.as_str();
        let mut cursors = self
            .session_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cursors.get(session).is_none_or(|cursor| seq >= *cursor) {
            return false;
        }
        cursors.remove(session);
        self.recovery_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session);
        true
    }

    fn apply_sequence(&mut self, seq: u64) -> SeqStep {
        let key = self.session.as_str();
        let mut seqs = self
            .session_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let step = seq_step(seqs.get(key).copied(), seq);
        if step == SeqStep::Duplicate {
            return step;
        }
        let mut recovering = self
            .recovery_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let SeqStep::Gap { expected } = step
            && self.reported_gap.take() != Some(seq)
        {
            if recovering.get(key) != Some(&expected) {
                recovering.insert(key.to_owned(), expected);
                self.finished = true;
            }
            return step;
        }
        recovering.remove(key);
        seqs.insert(key.to_owned(), seq);
        self.ack.send_replace(Some(seq));
        SeqStep::Apply
    }

    fn error_event(&self, code: norte_code_wire::ErrorCode, message: String) -> ServerEvent {
        ServerEvent {
            request_id: 0,
            session: Some(self.session.clone()),
            kind: norte_code_wire::ServerEventKind::Error(norte_code_wire::ErrorEvent {
                code,
                message,
            }),
        }
    }
}

impl Drop for ReaderState {
    fn drop(&mut self) {
        self.attached_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(self.session.as_str());
    }
}

async fn wait_for_command(
    command: &mut Option<CommandOutcome>,
) -> Result<Result<(), ClientError>, oneshot::error::RecvError> {
    match command {
        Some(outcome) => outcome.await,
        None => std::future::pending().await,
    }
}

async fn send_acks(
    http: reqwest::Client,
    url: String,
    token: Option<HeaderValue>,
    client_id: String,
    mut cursor: watch::Receiver<Option<u64>>,
) {
    let mut headers = HeaderMap::new();
    if let Some(token) = token {
        headers.insert(AUTHORIZATION, token);
    }
    if let Ok(value) = HeaderValue::from_str(&client_id) {
        headers.insert("x-norte-client-id", value);
    }
    while cursor.changed().await.is_ok() {
        tokio::time::sleep(ACK_INTERVAL).await;
        let seq = *cursor.borrow_and_update();
        let Some(last_seq) = seq else { continue };
        let frame = Envelope::new(
            FrameType::Standard(StandardFrameType::Ack),
            Ack { last_seq },
            timestamp_millis(),
        );
        let _ = http
            .post(&url)
            .headers(headers.clone())
            .timeout(ACK_TIMEOUT)
            .json(&frame)
            .send()
            .await;
    }
}

#[cfg(test)]
#[path = "../../tests/flows/stream_recovery.rs"]
mod tests;
