//! Scripted stream frames for deterministic TCP replay tests.
use super::Answer;
use raep_types::StandardFrameType;
use std::fmt::Write as _;

pub(super) fn body(answer: Answer, count: usize, request: &str) -> String {
    if let Answer::PublicationGap { durable } = answer {
        return publication_gap(durable, count, request);
    }

    let reset = matches!(answer, Answer::SequenceReset);
    let seqs: &[u64] = if reset {
        if count == 0 { &[10] } else { &[1, 2] }
    } else if count == 0 {
        &[1, 3]
    } else if matches!(answer, Answer::TruncatedGap) {
        &[3]
    } else {
        &[2, 3]
    };
    let mut body = String::new();
    for seq in seqs {
        if matches!(answer, Answer::Corrupt) && count == 0 && *seq == 3 {
            body.push_str("data: {invalid}\n\n");
        }
        let (kind, payload) = if reset && *seq == 1 {
            (StandardFrameType::SessionAttached, serde_json::json!({}))
        } else {
            (
                StandardFrameType::TokenDelta,
                serde_json::json!({"delta": seq.to_string(), "index": 0, "channel": "text"}),
            )
        };
        let mut frame =
            raep_types::Envelope::new(raep_types::FrameType::Standard(kind), payload, 0);
        frame.session_id = "session-1".to_owned();
        frame.seq = Some(*seq);
        frame.turn_id = raep_types::TurnId::new("opaque-replayed-turn").ok();
        norte_code_wire::set_runtime_turn(&mut frame.ext, 9);
        write!(
            body,
            "data: {}\n\n",
            serde_json::to_string(&frame).expect("frame")
        )
        .expect("write frame");
    }
    body
}

fn publication_gap(durable: bool, connection: usize, request: &str) -> String {
    let (cursor, next) = if durable { (2, 3) } else { (1, 2) };
    let mut body = String::new();
    let mut push = |seq: Option<u64>, kind, payload| {
        let mut frame =
            raep_types::Envelope::new(raep_types::FrameType::Standard(kind), payload, 0);
        frame.session_id = "session-1".to_owned();
        frame.seq = seq;
        writeln!(
            body,
            "data: {}\n",
            serde_json::to_string(&frame).expect("frame")
        )
        .expect("write frame");
    };
    let delta = || serde_json::json!({"delta": "retained", "index": 0, "channel": "text"});
    if connection == 0 {
        push(Some(1), StandardFrameType::TokenDelta, delta());
        push(
            durable.then_some(2),
            StandardFrameType::Error,
            serde_json::json!({"code":"REPLAY_UNAVAILABLE", "message":"publication interrupted"}),
        );
    } else {
        assert!(
            request
                .lines()
                .any(|line| line.eq_ignore_ascii_case(&format!("last-event-id: {cursor}")))
        );
        // The snapshot watermark is informational, not a delivery receipt.
        push(
            None,
            StandardFrameType::SessionAttached,
            serde_json::json!({"last_seq":97, "replay":{"truncated":true}}),
        );
    }
    // This frame is delivered only after reconnect even when it was in the original HTTP flush.
    push(Some(next), StandardFrameType::TokenDelta, delta());
    body
}
