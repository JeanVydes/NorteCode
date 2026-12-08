mod attachment;
mod commands;
mod jobs;
#[cfg(test)]
mod mock_host;
mod session;
mod session_cache;
mod stream;
mod turns;

use norte_code_wire::{ClientRequest, ServerEvent, SessionTitleSource};
use raep_types::{ClientInfo, Envelope, FrameType, SessionAttach, StandardFrameType, TurnId};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use crate::decode::{percent_encode, session_from_request, timestamp_millis};
use crate::error::ClientError;
use crate::frame::CommandResponseBody;
use crate::host_error::HostError;

pub(crate) use session_cache::SessionCache;

const MAX_JOBS_PER_SESSION: usize = 100;

/// HTTP client for the `NorteCode` RAEP command endpoint.
///
/// The transport returns canonical RAEP envelopes, while the compatibility
/// extension carries the original `NorteCode` event until all consumers
/// migrate.
pub struct RemoteClient {
    http: reqwest::Client,
    base_url: String,
    pub(crate) bearer_token: Option<HeaderValue>,
    agent_id: String,
    client_id: String,
    default_session: Option<String>,
    attached_sessions: Arc<Mutex<HashSet<String>>>,
    session_agents: Mutex<SessionCache<String>>,
    session_seq: Arc<Mutex<SessionCache<u64>>>,
    recovery_seq: Arc<Mutex<SessionCache<u64>>>,
    session_info: Mutex<SessionCache<norte_code_wire::SessionInfo>>,
    session_reasoning: Mutex<SessionCache<norte_code_wire::Reasoning>>,
    session_stats: Mutex<SessionCache<RemoteSessionStats>>,
    session_jobs: Mutex<SessionCache<Vec<norte_code_wire::JobInfo>>>,
    /// What this client can render and which optional features it negotiates
    /// on `SessionAttach`.
    capabilities: raep_types::ClientCapabilities,
}

/// Usage and context totals cached from a remote session.
#[derive(Clone, Debug)]
pub struct RemoteSessionStats {
    /// Total input tokens reported by the host.
    pub input_tokens: u64,
    /// Total output tokens reported by the host.
    pub output_tokens: u64,
    /// Total provider cache-read tokens.
    pub cache_read_tokens: u64,
    /// Total provider cache-write tokens.
    pub cache_write_tokens: u64,
    /// Total provider-reported cost.
    pub cost_usd: f64,
    /// Number of reported requests.
    pub requests: u64,
    /// Context tokens in the latest request.
    pub context_used: u64,
    /// Declared context window, when available.
    pub context_window: Option<u64>,
}

impl RemoteClient {
    /// Forgets every per-session cursor and cache after a service-wide reset.
    pub fn clear_session_state(&self) {
        self.attached_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.session_agents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.session_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.recovery_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.session_info
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.session_reasoning
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.session_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.session_jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// Creates a client using a server base URL such as
    /// `http://127.0.0.1:8080`.
    ///
    /// # Errors
    ///
    /// Returns an error when the bearer token is not a valid header value.
    pub fn new(
        base_url: impl Into<String>,
        bearer_token: Option<&str>,
        default_session: Option<String>,
    ) -> Result<Self, ClientError> {
        let original_token = bearer_token;
        let bearer_token = original_token
            .map(|token| {
                let mut value = b"Bearer ".to_vec();
                value.extend_from_slice(token.as_bytes());
                HeaderValue::from_bytes(&value)
                    .map_err(|error| ClientError::new(format!("invalid bearer token: {error}")))
            })
            .transpose()?;
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                // RAEP sends a keepalive every 15s, including idle sessions.
                .read_timeout(std::time::Duration::from_secs(45))
                .build()
                .map_err(|error| ClientError::new(format!("HTTP client: {error}")))?,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            bearer_token,
            agent_id: "norte-code".to_owned(),
            client_id: raep_types::FrameId::generate().to_string(),
            default_session,
            attached_sessions: Arc::new(Mutex::new(HashSet::new())),
            session_agents: Mutex::new(SessionCache::new()),
            session_seq: Arc::new(Mutex::new(SessionCache::new())),
            recovery_seq: Arc::new(Mutex::new(SessionCache::new())),
            session_info: Mutex::new(SessionCache::new()),
            session_reasoning: Mutex::new(SessionCache::new()),
            session_stats: Mutex::new(SessionCache::new()),
            session_jobs: Mutex::new(SessionCache::new()),
            capabilities: Self::default_client_capabilities(),
        })
    }

    /// Selects the agent identifier used for RAEP attachments.
    #[must_use]
    pub fn with_agent_id(mut self, agent_id: impl Into<String>) -> Self {
        self.agent_id = agent_id.into();
        self
    }

    /// Shares a caller identity with its command client so controller changes
    /// can be enforced across the event and command transports.
    #[must_use]
    pub fn with_client_id(mut self, client_id: impl Into<String>) -> Self {
        self.client_id = client_id.into();
        self
    }

    pub(crate) fn add_client_id_header(&self, headers: &mut HeaderMap) {
        if let Ok(value) = HeaderValue::from_str(&self.client_id) {
            headers.insert("x-norte-client-id", value);
        }
    }

    /// Associates an existing session with its owning agent before attaching.
    pub fn set_session_agent(&self, session_id: &str, agent_id: impl Into<String>) {
        self.session_agents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_owned(), agent_id.into());
    }

    /// Remembers the authoritative agent carried by a session resource before
    /// opening or reconnecting its event stream.
    pub fn remember_session_agent(&self, summary: &norte_code_wire::SessionSummary) {
        if let Some(agent) = summary.agent.as_ref() {
            self.set_session_agent(&summary.session_id, agent.id.clone());
        }
    }

    pub(crate) fn agent_for_session(&self, session_id: &str) -> String {
        self.session_agents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned()
            .unwrap_or_else(|| self.agent_id.clone())
    }

    /// Converts a Norte Code [`norte_code_wire::Reasoning`] into the
    /// `reasoning` fragment of a RAEP `agent_override` object (RFC 7).
    fn reasoning_override(reasoning: &norte_code_wire::Reasoning) -> serde_json::Value {
        let reasoning = match reasoning {
            norte_code_wire::Reasoning::Automatic => ReasoningOverride::automatic(),
            norte_code_wire::Reasoning::Disabled => ReasoningOverride::disabled(),
            norte_code_wire::Reasoning::Effort { effort } => ReasoningOverride::effort(effort),
            norte_code_wire::Reasoning::Budget { tokens } => ReasoningOverride::budget(*tokens),
        };
        serde_json::to_value(ReasoningFragment {
            reasoning: Some(reasoning),
        })
        .unwrap_or_default()
    }

    /// Fetches the public RAEP discovery information.
    ///
    /// # Errors
    ///
    /// Returns an error when the service cannot be reached or returns a
    /// non-success response.
    /// Selects the [`raep_types::ClientCapabilities`] sent on the next
    /// `SessionAttach` instead of the default negotiated set.
    ///
    /// The default negotiates every render modality the wire knows and
    /// `output.parts`, so a client that can render the outputs gets them
    /// without naming them. A text-only caller narrows `render` to `[Text]`
    /// and drops `features`; the host then only delivers text.
    #[must_use]
    pub fn with_capabilities(mut self, capabilities: raep_types::ClientCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// The capabilities negotiated when a caller does not narrow them.
    fn default_client_capabilities() -> raep_types::ClientCapabilities {
        raep_types::ClientCapabilities {
            render: vec![
                raep_types::Modality::Text,
                raep_types::Modality::Image,
                raep_types::Modality::Document,
                raep_types::Modality::Audio,
                raep_types::Modality::Video,
            ],
            features: vec![raep_types::ClientFeature::OutputParts],
            client_tools: Vec::new(),
        }
    }

    /// Fetches the public RAEP discovery information.
    ///
    /// # Errors
    ///
    /// Returns an error when the service cannot be reached or returns a
    /// non-success response.
    pub async fn info(&self) -> Result<serde_json::Value, ClientError> {
        let mut request = self.http.get(format!("{}/raep/v1/info", self.base_url));
        if let Some(token) = &self.bearer_token {
            request = request.header(AUTHORIZATION, token.clone());
        }

        let response = request
            .send()
            .await
            .map_err(|error| ClientError::new(format!("could not reach service: {error}")))?;
        let status = response.status();
        if !status.is_success() {
            return Err(ClientError::new(format!(
                "service discovery returned HTTP {status}"
            )));
        }
        response.json().await.map_err(|error| {
            ClientError::new(format!("invalid service discovery response: {error}"))
        })
    }

    /// Returns the last session metadata received from the service.
    #[must_use]
    pub fn session_info(&self, session: &str) -> Option<norte_code_wire::SessionInfo> {
        self.session_info
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .cloned()
    }

    /// Returns the last usage and context totals received for a session.
    #[must_use]
    pub fn session_stats(&self, session: &str) -> Option<RemoteSessionStats> {
        self.session_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .cloned()
    }

    /// Returns the last background-job list received for a session.
    #[must_use]
    pub fn session_jobs(&self, session: &str) -> Vec<norte_code_wire::JobInfo> {
        self.session_jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .cloned()
            .unwrap_or_default()
    }

    /// Returns the last session-scoped reasoning setting sent to the host.
    #[must_use]
    pub fn session_reasoning(&self, session: &str) -> Option<norte_code_wire::Reasoning> {
        self.session_reasoning
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .cloned()
    }

    /// Returns the last RAEP sequence observed for a session.
    #[must_use]
    pub fn last_seq(&self, session: &str) -> Option<u64> {
        self.session_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .copied()
    }

    /// Discard the cursor of a session whose local event consumer was closed.
    pub fn forget_event_cursor(&self, session: &str) {
        self.session_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session);
        self.recovery_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session);
    }

    /// Records a frame's sequence for its session, keeping the maximum seen.
    #[cfg(test)]
    pub(crate) fn note_seq(&self, session: &str, seq: u64) {
        let mut seqs = self
            .session_seq
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = seqs
            .get(session)
            .copied()
            .map_or(seq, |current| current.max(seq));
        seqs.insert(session, next);
    }

    /// Records the sequence of one raw RAEP frame, if it carries one.
    #[cfg(test)]
    pub(crate) fn note_frame_seq(&self, frame: &Envelope<Value>) {
        let Some(seq) = frame.seq else {
            return;
        };
        if !frame.session_id.is_empty() {
            self.note_seq(&frame.session_id, seq);
        }
    }

    pub(crate) fn session_for(&self, request: &ClientRequest) -> String {
        session_from_request(request)
            .or_else(|| self.default_session.clone())
            .unwrap_or_else(|| "default".to_owned())
    }

    pub(crate) fn command_url(&self, session_id: &str) -> String {
        format!(
            "{}/raep/v1/sessions/{}/commands",
            self.base_url,
            percent_encode(session_id)
        )
    }

    /// Posts a standard frame to the command endpoint and returns the
    /// response's frames. The payload is already a typed value; this is
    /// the one place the standard-command POST is built.
    pub(crate) async fn post_standard(
        &self,
        session: &str,
        kind: FrameType,
        payload: Value,
    ) -> Result<Vec<Envelope<Value>>, ClientError> {
        self.post_standard_for_turn(session, kind, payload, None)
            .await
    }

    /// Posts a standard frame that belongs to a turn.
    pub(crate) async fn post_standard_for_turn(
        &self,
        session: &str,
        kind: FrameType,
        payload: Value,
        turn: Option<&TurnId>,
    ) -> Result<Vec<Envelope<Value>>, ClientError> {
        self.ensure_attached(session).await?;
        self.with_attachment(session, || {
            self.post_standard_frame(session, &kind, payload.clone(), turn)
        })
        .await
    }

    async fn post_standard_frame(
        &self,
        session: &str,
        kind: &FrameType,
        payload: Value,
        turn: Option<&TurnId>,
    ) -> Result<Vec<Envelope<Value>>, ClientError> {
        let mut headers = HeaderMap::new();
        if let Some(token) = &self.bearer_token {
            headers.insert(AUTHORIZATION, token.clone());
        }
        self.add_client_id_header(&mut headers);
        let mut frame = Envelope::new(kind.clone(), payload, timestamp_millis());
        frame.session_id = session.to_owned();
        frame.turn_id = turn.cloned();
        let response = self
            .http
            .post(self.command_url(session))
            .headers(headers)
            .json(&frame)
            .send()
            .await
            .map_err(|error| ClientError::new(format!("RAEP command failed: {error}")))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| ClientError::new(format!("invalid RAEP command response: {error}")))?;
        if !status.is_success() {
            return Err(Self::command_error(&body));
        }
        serde_json::from_str::<CommandResponseBody>(&body)
            .map(|body| body.events)
            .map_err(|error| ClientError::new(format!("invalid RAEP command response: {error}")))
    }

    /// The refusal the host reported, read from a refused command's body.
    pub(crate) fn command_error(body: &str) -> ClientError {
        if let Some(refusal) = HostError::parse(body) {
            return ClientError::from_host(refusal);
        }
        let message = serde_json::from_str::<CommandResponseBody>(body)
            .ok()
            .and_then(|body| body.error)
            .map(|error| error.message)
            .filter(|message| !message.trim().is_empty())
            .unwrap_or_else(|| "RAEP command failed".to_owned());
        ClientError::new(message)
    }

    /// Posts a standard `SESSION_CONFIGURE` frame (RFC 8.1) with an
    /// `agent_override` fragment and streams the resulting events. The wire
    /// shape is the spec's — `agent_id`, `agent_override`, `options`,
    /// `apply` — not a serialised command enum; the host maps its known
    /// fields onto its service. Operations without an `agent_override`
    /// equivalent (resume, compact, jobs, questions) do not go through
    /// here: they use the extension command or their standard frame.
    pub(crate) fn remember_sessions(&self, events: &[ServerEvent]) {
        let mut cache = self
            .session_info
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stats = self
            .session_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut jobs = self
            .session_jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for event in events {
            match &event.kind {
                norte_code_wire::ServerEventKind::SessionList(list) => {
                    for session in &list.sessions {
                        cache.insert(session.session.as_str().to_owned(), session.clone());
                    }
                }
                norte_code_wire::ServerEventKind::SessionCreated(created) => {
                    if let Some(key) = &event.session {
                        cache.insert(
                            key.as_str().to_owned(),
                            norte_code_wire::SessionInfo {
                                session: key.clone(),
                                title: created.title.clone(),
                                title_source: SessionTitleSource::User,
                                provider: None,
                                model: None,
                                created_at: None,
                                updated_at: None,
                                last_activity_at: None,
                                turn_count: None,
                                phase: norte_code_wire::Phase::Idle,
                                reasoning: None,
                                parent: None,
                                archived: false,
                            },
                        );
                    }
                }
                norte_code_wire::ServerEventKind::SessionRenamed(renamed) => {
                    if let Some(key) = &event.session
                        && let Some(info) = cache.get_mut(key.as_str())
                    {
                        info.title = Some(renamed.title.clone());
                    }
                }
                norte_code_wire::ServerEventKind::ModelChanged(changed) => {
                    if let Some(key) = &event.session
                        && let Some(info) = cache.get_mut(key.as_str())
                    {
                        info.provider = Some(changed.provider.clone());
                        info.model = Some(changed.model.clone());
                    }
                }
                norte_code_wire::ServerEventKind::ModelQueued(changed) => {
                    if let Some(key) = &event.session
                        && let Some(info) = cache.get_mut(key.as_str())
                    {
                        info.provider = Some(changed.provider.clone());
                        info.model = Some(changed.model.clone());
                    }
                }
                norte_code_wire::ServerEventKind::SessionStats(stats_event) => {
                    if let Some(key) = &event.session {
                        stats.insert(
                            key.as_str().to_owned(),
                            RemoteSessionStats {
                                input_tokens: stats_event.input_tokens,
                                output_tokens: stats_event.output_tokens,
                                cache_read_tokens: stats_event.cache_read_tokens,
                                cache_write_tokens: stats_event.cache_write_tokens,
                                cost_usd: stats_event.cost_usd,
                                requests: stats_event.requests,
                                context_used: stats_event.context_used,
                                context_window: stats_event.context_window,
                            },
                        );
                    }
                }
                norte_code_wire::ServerEventKind::JobList(list) => {
                    if let Some(key) = &event.session {
                        let mut bounded = list.jobs.clone();
                        bounded.truncate(MAX_JOBS_PER_SESSION);
                        jobs.insert(key.as_str().to_owned(), bounded);
                    }
                }
                _ => {}
            }
        }
    }

    /// Ensures the session has an active attachment for commands.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] when the attach command fails.
    pub async fn ensure_attached(&self, session_id: &str) -> Result<(), ClientError> {
        if self
            .attached_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(session_id)
        {
            return Ok(());
        }
        let mut headers = HeaderMap::new();
        if let Some(token) = &self.bearer_token {
            headers.insert(AUTHORIZATION, token.clone());
        }
        self.add_client_id_header(&mut headers);
        let response = self
            .http
            .post(self.command_url(session_id))
            .headers(headers)
            .json(&Envelope::new(
                FrameType::Standard(StandardFrameType::SessionAttach),
                serde_json::to_value(SessionAttach {
                    agent_id: self.agent_for_session(session_id),
                    agent_override: None,
                    create_if_missing: Some(false),
                    mode: None,
                    takeover: None,
                    resume_from_seq: self.last_seq(session_id),
                    capabilities: Some(self.capabilities.clone()),
                    // Client identity (RFC 6): diagnostics only. No behavior
                    // hangs off this; it names the client in the server log.
                    client_info: Some(ClientInfo {
                        name: Some("norte-cli".to_owned()),
                        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
                    }),
                    options: None,
                })
                .unwrap_or(Value::Null),
                timestamp_millis(),
            ))
            .send()
            .await
            .map_err(|error| ClientError::new(format!("RAEP attach failed: {error}")))?;
        let status = response.status();
        let body: CommandResponseBody = response
            .json()
            .await
            .map_err(|error| ClientError::new(format!("invalid RAEP attach response: {error}")))?;
        if !status.is_success() {
            return Err(ClientError::new(body.error_message()));
        }
        self.attached_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_owned());
        Ok(())
    }
}

/// The `reasoning` half of an `agent_override` fragment (RFC 7).
///
/// The fields are optional because the host reads each mode by what it carries:
/// `off` and `auto` name only the mode, while `on` adds an effort or a budget.
#[derive(serde::Serialize)]
struct ReasoningOverride {
    mode: norte_code_wire::overrides::ReasoningMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_tokens: Option<u32>,
}

impl ReasoningOverride {
    fn automatic() -> Self {
        Self::mode(norte_code_wire::overrides::ReasoningMode::Auto)
    }

    fn disabled() -> Self {
        Self::mode(norte_code_wire::overrides::ReasoningMode::Off)
    }

    fn effort(effort: &str) -> Self {
        Self {
            effort: Some(effort.to_owned()),
            ..Self::mode(norte_code_wire::overrides::ReasoningMode::On)
        }
    }

    fn budget(tokens: u32) -> Self {
        Self {
            budget_tokens: Some(tokens),
            ..Self::mode(norte_code_wire::overrides::ReasoningMode::On)
        }
    }

    fn mode(mode: norte_code_wire::overrides::ReasoningMode) -> Self {
        Self {
            mode,
            effort: None,
            budget_tokens: None,
        }
    }
}

/// The object an override fragment wraps its reasoning in.
#[derive(serde::Serialize)]
struct ReasoningFragment {
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ReasoningOverride>,
}
