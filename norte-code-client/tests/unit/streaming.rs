use super::*;
use crate::DecodedEvent;

#[test]

fn classifies_sequence_steps() {
    assert_eq!(seq_step(None, 1), SeqStep::Apply);
    assert_eq!(seq_step(Some(4), 5), SeqStep::Apply);
    assert_eq!(seq_step(Some(4), 4), SeqStep::Duplicate);
    assert_eq!(seq_step(Some(4), 3), SeqStep::Duplicate);
    assert_eq!(seq_step(Some(4), 6), SeqStep::Gap { expected: 5 });
    assert_eq!(seq_step(Some(u64::MAX), u64::MAX), SeqStep::Duplicate);
}
#[test]

fn tracks_last_sequence_per_session_and_keeps_the_maximum() {
    let client = RemoteClient::new("http://localhost:8080", None, None).expect("client creates");
    assert_eq!(client.last_seq("session-1"), None);
    client.note_seq("session-1", 7);
    assert_eq!(client.last_seq("session-1"), Some(7));
    client.note_seq("session-1", 4);
    assert_eq!(
        client.last_seq("session-1"),
        Some(7),
        "an older frame must not move the cursor backwards"
    );
    client.note_seq("session-1", 9);
    assert_eq!(client.last_seq("session-1"), Some(9));
    client.note_seq("session-2", 3);
    assert_eq!(client.last_seq("session-2"), Some(3));
    assert_eq!(client.last_seq("session-1"), Some(9));
}
#[test]

fn records_sequence_from_raw_frames_only() {
    let client = RemoteClient::new("http://localhost:8080", None, None).expect("client creates");
    let mut first = frame(
        FrameType::Extension("norte_code".to_owned()),
        "session-1",
        serde_json::json!({}),
    );
    first.seq = Some(12);
    client.note_frame_seq(&first);
    assert_eq!(client.last_seq("session-1"), Some(12));
    let without_seq = frame(
        FrameType::Extension("norte_code".to_owned()),
        "session-1",
        serde_json::json!({}),
    );
    client.note_frame_seq(&without_seq);
    assert_eq!(client.last_seq("session-1"), Some(12));
    let empty_session = frame(
        FrameType::Extension("norte_code".to_owned()),
        "",
        serde_json::json!({}),
    );
    let mut empty_session = empty_session;
    empty_session.seq = Some(99);
    client.note_frame_seq(&empty_session);
    assert_eq!(client.last_seq(""), None);
}
#[test]

fn drains_sse_blocks_in_order_and_reaches_past_the_terminal() {
    let mut buffer = concat!(
        "event: turn_state_changed\n",
        "data: {\"version\":\"1.0\",\"id\":\"frame-1\",\"seq\":1,\"session_id\":\"session-1\",\"timestamp\":0,\"payload\":{\"event\":\"turn_state_changed\",\"state\":{\"state\":\"finished\",\"phase\":\"idle\",\"committed\":true},\"turn\":1}}\n",
        "\n",
        "event: SESSION_STATS\n",
        "data: {\"session_id\":\"session-1\",\"seq\":2,\"payload\":{\"event\":\"session_stats\",\"input_tokens\":10,\"output_tokens\":4,\"cache_read_tokens\":2,\"cache_write_tokens\":1,\"cost_usd\":0.25,\"requests\":2,\"context_used\":14,\"context_window\":100}}\n",
        "\n",
        "data: {\"session_id\":\"session-1\",\"seq\":3,\"payload\":{\"event\":\"session_stats\",\"input_tokens\":11,\"output_tokens\":5,\"cache_read_tokens\":2,\"cache_write_tokens\":1,\"cost_usd\":0.26,\"requests\":3,\"context_used\":15,\"context_window\":100}}"
    )
    .to_owned()
    .into_bytes();
    let drained = drain_sse_buffer(&mut buffer);
    assert_eq!(drained.len(), 2);
    assert!(drained[0].1, "the terminal event is flagged");
    assert_eq!(drained[0].2, Some(1));
    assert!(
        !drained[1].1,
        "the event after the terminal is not terminal but still drains"
    );
    assert_eq!(drained[1].2, Some(2));
    // The partial trailing block is left for the next chunk.
    assert!(String::from_utf8_lossy(&buffer).contains("\"seq\":3"));
}
#[test]

fn an_oversized_sse_buffer_is_capped_without_losing_the_tail() {
    let mut buffer = Vec::new();
    for index in 0..300_000 {
        buffer.extend_from_slice(format!("data: {{\"n\":{index}}}\n\n").as_bytes());
    }
    let tail = "data: {\"n\":299999}\n\n".to_owned();
    assert!(buffer.len() > MAX_SSE_BUFFER_BYTES);

    assert!(
        cap_sse_buffer(&mut buffer),
        "a cut inside a block is reported"
    );

    assert!(buffer.len() <= MAX_SSE_BUFFER_BYTES);
    assert!(buffer.ends_with(tail.as_bytes()));
}
#[test]

fn counts_unrecognized_raep_frames_before_checking_known_event_sequences() {
    let mut buffer = Vec::from(
        "data: {\"version\":\"1.0\",\"id\":\"frame-1\",\"seq\":1,\"session_id\":\"s\",\"timestamp\":0,\"type\":\"TOKEN_DELTA\",\"payload\":{\"channel\":\"text\",\"delta\":\"a\",\"index\":0}}\n\n\
         data: {\"version\":\"1.0\",\"id\":\"frame-2\",\"seq\":2,\"session_id\":\"s\",\"timestamp\":0,\"type\":\"SESSION_STATE\",\"payload\":{}}\n\n\
         data: {\"version\":\"1.0\",\"id\":\"frame-3\",\"seq\":3,\"session_id\":\"s\",\"timestamp\":0,\"type\":\"TOKEN_DELTA\",\"payload\":{\"channel\":\"text\",\"delta\":\"b\",\"index\":0}}\n\n"
            .as_bytes(),
    );

    let drained = drain_sse_buffer(&mut buffer);

    assert_eq!(drained.len(), 3);
    assert_eq!(drained[0].2, Some(1));
    assert!(drained[1].0.is_none());
    assert_eq!(drained[1].2, Some(2));
    assert!(drained[2].0.is_some());
    assert_eq!(drained[2].2, Some(3));
}

#[test]
fn an_undecodable_frame_is_reported_not_dropped() {
    let mut buffer = Vec::from(
        "data: {not json}\n\ndata: {\"version\":\"1.0\",\"id\":\"f\",\"seq\":4,\"session_id\":\"s\",\"timestamp\":0,\"type\":\"SESSION_STATE\",\"payload\":{}}\n\n"
            .as_bytes(),
    );

    let frames = take_sse_frames(&mut buffer);

    assert_eq!(frames.len(), 2, "the unreadable frame keeps its place");
    assert!(frames[0].lost.is_some(), "it is reported as lost");
    assert!(frames[0].event.is_none());
    assert_eq!(frames[1].seq, Some(4), "the next frame still decodes");
}

#[test]
fn an_oversized_partial_frame_without_a_delimiter_is_reported() {
    let mut partial = vec![b'a'; MAX_SSE_BUFFER_BYTES.saturating_add(1)];
    let events = take_sse_events(&mut partial);
    assert!(
        matches!(events.as_slice(), [DecodedEvent { event: norte_code_wire::ServerEvent { kind: norte_code_wire::ServerEventKind::Error(error), .. }, seq: None, .. }] if error.code == norte_code_wire::ErrorCode::ReplayUnavailable)
    );
}

#[test]
fn a_bad_frame_ends_the_batch_before_a_later_cursor() {
    let mut bytes = b"data: {broken}\n\ndata: {}\n\n".to_vec();
    let events = take_sse_events(&mut bytes);
    assert!(
        matches!(events.as_slice(), [DecodedEvent { event: norte_code_wire::ServerEvent { kind: norte_code_wire::ServerEventKind::Error(error), .. }, seq: None, .. }] if error.code == norte_code_wire::ErrorCode::ReplayUnavailable)
    );
}
