use norte_code_wire::{ErrorCode, ServerEvent, SessionKey};

use crate::decode::{DecodedEvent, decode_frame};

/// The largest SSE byte buffer one stream keeps between flushes.
pub(crate) const MAX_SSE_BUFFER_BYTES: usize = 4 * 1024 * 1024;

/// Drop whole completed blocks before letting a stalled stream grow without end.
///
/// Returns whether bytes were dropped from the middle of a block, which is a
/// frame the reader will never see whole: the caller reports it instead of
/// treating the stream as if nothing had been there.
pub(crate) fn cap_sse_buffer(buffer: &mut Vec<u8>) -> bool {
    let overflow = buffer.len().saturating_sub(MAX_SSE_BUFFER_BYTES);
    if overflow == 0 {
        return false;
    }
    let boundary = buffer
        .get(..overflow)
        .unwrap_or_default()
        .windows(2)
        .rposition(|window| window == b"\n\n")
        .map_or(overflow, |index| index.saturating_add(2));
    buffer.drain(..boundary);
    if let Some(excess) = buffer.len().checked_sub(MAX_SSE_BUFFER_BYTES) {
        buffer.drain(..excess);
        return true;
    }
    false
}

#[cfg(feature = "native")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeqStep {
    Apply,
    Duplicate,
    Gap { expected: u64 },
}

#[cfg(feature = "native")]
pub(crate) fn seq_step(previous: Option<u64>, seq: u64) -> SeqStep {
    match previous {
        Some(previous) if seq <= previous => SeqStep::Duplicate,
        Some(previous) if seq > previous.saturating_add(1) => SeqStep::Gap {
            expected: previous.saturating_add(1),
        },
        _ => SeqStep::Apply,
    }
}

/// The offset of the next complete SSE block and the length of its delimiter.
///
/// Both `\n\n` and `\r\n\r\n` are boundaries; the earliest one wins.
fn next_boundary(buffer: &[u8]) -> Option<(usize, usize)> {
    buffer
        .windows(2)
        .enumerate()
        .find_map(|(index, pair)| match pair {
            b"\n\n" => Some((index, 2)),
            b"\r\n"
                if buffer.get(index.saturating_add(2)..index.saturating_add(4))
                    == Some(b"\r\n") =>
            {
                Some((index, 4))
            }
            _ => None,
        })
}

/// The envelope fields this reader fills, with defaults for the ones the spec
/// makes optional or the host omits on canonical-only frames.
#[derive(serde::Deserialize)]
struct FrameIn {
    #[serde(default)]
    version: String,
    #[serde(default)]
    id: Option<raep_types::FrameId>,
    #[serde(default)]
    seq: Option<u64>,
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    turn_id: Option<raep_types::TurnId>,
    #[serde(default)]
    job_id: Option<raep_types::JobId>,
    #[serde(default)]
    timestamp: i64,
    // The envelope's field is spelled `type` on the wire.
    #[serde(default, rename = "type")]
    kind: Option<raep_types::FrameType>,
    #[serde(default)]
    payload: serde_json::Value,
    #[serde(default)]
    ext: Option<serde_json::Value>,
}

impl FrameIn {
    fn into_envelope(self) -> raep_types::Envelope<serde_json::Value> {
        raep_types::Envelope {
            version: if self.version.is_empty() {
                raep_types::WIRE_VERSION.to_owned()
            } else {
                self.version
            },
            id: self.id.unwrap_or_else(raep_types::FrameId::generate),
            seq: self.seq,
            reference: None,
            session_id: self.session_id,
            turn_id: self.turn_id,
            job_id: self.job_id,
            timestamp: self.timestamp,
            // A canonical-only block names its event in the payload, not in
            // the envelope: that is a valid frame, not a broken one.
            kind: self
                .kind
                .unwrap_or_else(|| raep_types::FrameType::Extension("canonical".to_owned())),
            payload: self.payload,
            ext: self.ext,
        }
    }
}

/// Drains every complete SSE block from `buffer` into decoded events.
///
/// A trailing partial block stays in the buffer for the next chunk. Blocks
/// that carry no `data:` field (keepalives, comments) and blocks that do not
/// decode are skipped, so a foreign event never wedges the stream. This is
/// the one SSE reader: every client feeds it bytes and receives protocol
/// events, so parsing cannot drift between clients.
pub fn take_sse_events(buffer: &mut Vec<u8>) -> Vec<DecodedEvent> {
    take_sse_frames(buffer)
        .into_iter()
        .filter_map(|frame| frame.event)
        .collect()
}

pub(crate) struct SseFrame {
    pub(crate) event: Option<DecodedEvent>,
    /// Why a frame was dropped, when one was.
    pub(crate) lost: Option<String>,
    #[cfg(feature = "native")]
    pub(crate) seq: Option<u64>,
    #[cfg(feature = "native")]
    pub(crate) attached: bool,
}

impl SseFrame {
    /// A frame the reader could not decode, kept so the loss is reported.
    fn lost(reason: &str) -> Self {
        Self {
            event: None,
            lost: Some(reason.to_owned()),
            #[cfg(feature = "native")]
            seq: None,
            #[cfg(feature = "native")]
            attached: false,
        }
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) fn take_sse_frames(buffer: &mut Vec<u8>) -> Vec<SseFrame> {
    let mut events = Vec::new();
    let mut consumed = 0;
    while let Some(rest) = buffer.get(consumed..)
        && let Some((end, delimiter)) = next_boundary(rest)
    {
        let block = rest.get(..end).unwrap_or_default();
        consumed = consumed.saturating_add(end).saturating_add(delimiter);
        if block.len() > MAX_SSE_BUFFER_BYTES {
            events.push(SseFrame::lost(
                "the frame is larger than the stream's buffer",
            ));
            continue;
        }
        let Ok(block) = std::str::from_utf8(block) else {
            events.push(SseFrame::lost("the frame is not valid UTF-8"));
            continue;
        };
        let data = block
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");
        if data.is_empty() {
            continue;
        }
        let Ok(frame) = serde_json::from_str::<FrameIn>(&data) else {
            events.push(SseFrame::lost("the frame is not the JSON envelope"));
            continue;
        };
        let frame = frame.into_envelope();
        let seq = frame.seq;
        let attached = frame.kind
            == raep_types::FrameType::Standard(raep_types::StandardFrameType::SessionAttached);
        let attached_payload = attached
            .then(|| {
                serde_json::from_value::<norte_code_wire::SessionAttachedPayload>(
                    frame.payload.clone(),
                )
                .ok()
            })
            .flatten();
        let replay_truncated = attached_payload
            .as_ref()
            .is_some_and(|attached| attached.replay.truncated);
        let event = if replay_truncated {
            Some(DecodedEvent {
                event: ServerEvent {
                    request_id: 0,
                    session: (!frame.session_id.is_empty())
                        .then(|| SessionKey::new(frame.session_id.clone())),
                    kind: norte_code_wire::ServerEventKind::Error(norte_code_wire::ErrorEvent {
                        code: ErrorCode::ReplayUnavailable,
                        message: "Some events are no longer available; the session history needs to be reloaded.".to_owned(),
                    }),
                },
                seq,
                turn_id: frame.turn_id.as_ref().map(ToString::to_string),
                job_id: frame.job_id.as_ref().map(ToString::to_string),
                timestamp: frame.timestamp,
            })
        } else {
            match decode_frame(&frame) {
                Ok(event) => event,
                Err(error) => Some(DecodedEvent {
                    event: ServerEvent {
                        request_id: 0,
                        session: (!frame.session_id.is_empty())
                            .then(|| SessionKey::new(frame.session_id.clone())),
                        kind: norte_code_wire::ServerEventKind::Error(
                            norte_code_wire::ErrorEvent {
                                code: ErrorCode::Internal,
                                message: error.to_string(),
                            },
                        ),
                    },
                    seq,
                    turn_id: frame.turn_id.as_ref().map(ToString::to_string),
                    job_id: frame.job_id.as_ref().map(ToString::to_string),
                    timestamp: frame.timestamp,
                }),
            }
        };
        events.push(SseFrame {
            event,
            lost: None,
            #[cfg(feature = "native")]
            seq,
            #[cfg(feature = "native")]
            attached,
        });
        if let Some(attached) = attached_payload {
            events.push(SseFrame {
                lost: None,
                event: Some(DecodedEvent {
                    event: ServerEvent {
                        request_id: 0,
                        session: (!frame.session_id.is_empty())
                            .then(|| SessionKey::new(frame.session_id.clone())),
                        kind: norte_code_wire::ServerEventKind::AttachmentState(
                            norte_code_wire::AttachmentStateEvent {
                                client_id: attached.client_id,
                                revoked: false,
                                mode: attached.mode,
                                active_turn: attached.active_turn,
                            },
                        ),
                    },
                    // This is a client-side normalized snapshot of the frame
                    // above, not a second wire frame. It must not advance or
                    // duplicate the event cursor.
                    seq: None,
                    turn_id: None,
                    job_id: None,
                    timestamp: frame.timestamp,
                }),
                #[cfg(feature = "native")]
                seq: None,
                #[cfg(feature = "native")]
                attached: false,
            });
        }
    }
    buffer.drain(..consumed);
    if cap_sse_buffer(buffer) {
        events.push(SseFrame::lost(
            "the stream outgrew its buffer and a partial frame was dropped",
        ));
    }
    events
}

/// Drains SSE blocks for the HTTP adapter, flagging terminal events.
///
/// Events after a terminal in the same flush must still reach the caller, so
/// the drain never stops at one.
#[cfg(all(test, feature = "native"))]
pub(crate) fn drain_sse_buffer(
    buffer: &mut Vec<u8>,
) -> Vec<(Option<ServerEvent>, bool, Option<u64>)> {
    take_sse_frames(buffer)
        .into_iter()
        .map(|frame| {
            let terminal = frame.event.as_ref().is_some_and(|decoded| {
                matches!(
                    decoded.event.kind,
                    norte_code_wire::ServerEventKind::TurnFinished { .. }
                        | norte_code_wire::ServerEventKind::TurnStopped { .. }
                )
            });
            (
                frame.event.map(|decoded| decoded.event),
                terminal,
                frame.seq,
            )
        })
        .collect()
}
