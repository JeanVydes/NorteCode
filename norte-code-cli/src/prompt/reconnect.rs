//! A submitted headless turn may outlive its transport. Recover observation, never submission.
use std::time::Duration;

use futures_util::StreamExt as _;
use norte_code_client::{AttachMode, DecodedEvent, EventStream, PromptSubmission, RemoteClient};

use super::{Failure, FailureKind};

pub(super) async fn read(
    client: &RemoteClient,
    session: &str,
    stream: &mut EventStream,
    submission: Option<&PromptSubmission>,
    may_reopen: &mut bool,
    remaining: Option<Duration>,
    seconds: u64,
) -> Result<Option<DecodedEvent>, Failure> {
    let read = async {
        let event = stream.next().await;
        if event.is_some()
            || submission.is_none()
            || !*may_reopen
            || client.last_seq(session).is_none()
        {
            return Ok(event);
        }
        *may_reopen = false;
        // Drop the exhausted reader's attachment bookkeeping before registering its replacement.
        // The companion, not the reader, owns the last durable cursor.
        *stream = Box::pin(futures_util::stream::empty());
        // The same companion supplies Last-Event-ID. Neither a controller attach POST
        // nor a takeover is needed to read replay for the existing submitted turn.
        *stream = client
            .open_events_with_mode(session, Some(AttachMode::Observer), Some(false))
            .await
            .map_err(|error| {
                Failure::new(
                    FailureKind::Stream,
                    format!("could not resume the event stream: {error}"),
                )
            })?;
        Ok(stream.next().await)
    };
    if let Some(remaining) = remaining {
        tokio::time::timeout(remaining, read).await.map_err(|_| {
            Failure::new(
                FailureKind::Timeout,
                format!("the turn was silent for {seconds}s; the session is {session}"),
            )
        })?
    } else {
        read.await
    }
}
