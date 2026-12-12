//! Private, non-replayable review capability belonging to one authenticated SSE attachment.
use super::{EventReader, EventStream, RemoteClient};
use crate::{ClientError, Endpoint};
use futures_util::StreamExt as _;
use norte_code_wire::approval::{CONTROLLER_HEADER, Decision, Invocation, REVIEW_REQUEST_HEADER};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap};
use std::time::Duration;

/// Requests for one session only. Never format, persist or copy the controller secret into a frame.
pub struct ApprovalReview {
    http: reqwest::Client,
    headers: HeaderMap,
    endpoint: reqwest::Url,
    session: String,
}
const WINDOW: usize = 16;
const MAX_RESPONSE: usize = 2 * 1024 * 1024;

fn err(message: &'static str) -> ClientError {
    ClientError::new(message)
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn secure(origin: &reqwest::Url) -> bool {
    origin.username().is_empty()
        && origin.password().is_none()
        && origin.query().is_none()
        && origin.fragment().is_none()
        && (origin.scheme() == "https"
            || (origin.scheme() == "http"
                && origin.host_str().is_some_and(|h| {
                    h == "localhost"
                        || h.trim_matches(['[', ']'])
                            .parse::<std::net::IpAddr>()
                            .is_ok_and(|ip| ip.is_loopback())
                })))
}

impl RemoteClient {
    /// Open the session's one interactive controller stream. Never attempts takeover or downgrades to an observer.
    ///
    /// # Errors
    /// Refuses an unauthenticated, insecure, redirected or rejected attachment, or a peer lacking private review.
    pub async fn open_review_controller(
        &self,
        session: &str,
    ) -> Result<(EventStream, ApprovalReview), ClientError> {
        let origin =
            reqwest::Url::parse(&self.base_url).map_err(|_| err("invalid review service URL"))?;
        if !valid_id(session) || session == "new" || !secure(&origin) {
            return Err(err(
                "review needs an existing session and HTTPS or loopback",
            ));
        }
        let mut bearer = self
            .bearer_token
            .clone()
            .filter(|t| t.as_bytes().len() > 7)
            .ok_or_else(|| err("interactive review requires bearer authentication"))?;
        bearer.set_sensitive(true);
        // The private header is not a standard auth header: redirects must not be
        // followed, including when fetching/answering prompts after the handshake.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(45))
            .build()
            .map_err(|_| err("could not open private HTTP client"))?;
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, bearer);
        self.add_client_id_header(&mut headers);
        let url = self.events_url_with_mode(
            session,
            Some(raep_types::AttachMode::Controller),
            Some(false),
        );
        let response = http
            .get(url)
            .headers(headers.clone())
            .header(ACCEPT, "text/event-stream")
            .header(REVIEW_REQUEST_HEADER, "interactive")
            .send()
            .await
            .map_err(|_| err("could not connect the private review stream"))?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(err("host refused the private controller attachment"));
        }
        let mut secret = response
            .headers()
            .get(CONTROLLER_HEADER)
            .filter(|v| !v.is_empty())
            .cloned()
            .ok_or_else(|| err("host did not grant private interactive review"))?;
        secret.set_sensitive(true);
        headers.insert(CONTROLLER_HEADER, secret);
        let endpoint = reqwest::Url::parse(&format!(
            "{}{}{}",
            self.base_url,
            Endpoint::Session { id: session }.path(),
            "/approvals"
        ))
        .map_err(|_| err("invalid review endpoint"))?;
        let stream = Box::pin(EventReader::read(
            self.reader(session),
            session.to_owned(),
            response,
            None,
        ));
        Ok((
            stream,
            ApprovalReview {
                http,
                headers,
                endpoint,
                session: session.to_owned(),
            },
        ))
    }
}
#[path = "review/action.rs"]
mod action;
#[path = "review/summary.rs"]
mod summary;
pub use summary::SummaryReview;

impl ApprovalReview {
    /// Fetch current pending invocations over the private channel. Never replay or log the returned arguments.
    ///
    /// # Errors
    /// Returns only sanitized failures, including a withdrawn lease or an invalid/oversized response.
    pub async fn pending(&self) -> Result<Vec<Invocation>, ClientError> {
        let resp = self
            .http
            .get(self.endpoint.clone())
            .headers(self.headers.clone())
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|_| err("private review list unavailable"))?;
        if resp.status() != reqwest::StatusCode::OK {
            return Err(err(
                "private review list refused; check controller attachment",
            ));
        }
        let mut bytes = Vec::new();
        let mut chunks = resp.bytes_stream();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(|_| err("private review list interrupted"))?;
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE {
                return Err(err("oversized private review list"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let rows: Vec<Invocation> =
            serde_json::from_slice(&bytes).map_err(|_| err("invalid private review list"))?;
        if rows.len() > WINDOW || rows.iter().any(|r| !valid_id(&r.id)) {
            return Err(err("invalid private review window"));
        }
        Ok(rows)
    }
    /// Explicit one-shot response for an invocation returned on **this** session's lease.
    ///
    /// # Errors
    /// A stale, revoked or already answered prompt fails. An ambiguous network result is not retried.
    pub async fn decide(&self, id: &str, decision: Decision) -> Result<(), ClientError> {
        if !valid_id(id) {
            return Err(err("invalid approval identifier"));
        }
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|()| err("invalid review origin"))?
            .push(id);
        let response = self
            .http
            .post(url)
            .headers(self.headers.clone())
            .timeout(Duration::from_secs(5))
            .json(&decision)
            .send()
            .await
            .map_err(|_| {
                err("decision delivery uncertain; do not retry without reviewing again")
            })?;
        if response.status() == reqwest::StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(err("decision refused or withdrawn; create no grant"))
        }
    }
}
