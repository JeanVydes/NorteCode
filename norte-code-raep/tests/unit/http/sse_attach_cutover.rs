//! The SSE prelude and the original scoped receiver form one cursor, not two sorted snapshots.
use super::{Frame, LiveDelivery};
use raep_types::{FrameType, StandardFrameType};
use serde_json::Value;

fn frame(seq: Option<u64>, kind: StandardFrameType) -> Frame {
    let mut frame = Frame::new(FrameType::Standard(kind), Value::Null, 0);
    frame.session_id = "parent".into();
    frame.seq = seq;
    frame
}

#[tokio::test]
async fn attachment_preserves_two_interleaved_updates_with_and_without_replay() {
    use StandardFrameType::{ChildSessionUpdated, Error, SessionAttached, SessionState};
    for resume in [false, true] {
        let events = LiveDelivery::new(16);
        let mut live = events.scoped("parent");
        let replay = frame(Some(137), SessionState);
        let attached = frame(Some(138), SessionAttached);
        let state = frame(Some(141), SessionState);
        let private = frame(None, Error);
        let mut initial = Vec::new();
        if resume {
            // The replay captured an event that was also published after subscription.
            events.send(replay.clone());
            initial.push(replay.clone());
        }
        live.record_replay(&initial);
        initial.extend([attached.clone(), state.clone(), private.clone()]);
        if resume {
            initial.push(replay.clone());
        }
        live.retain_sse_prelude(&mut initial);
        events.send(attached);
        events.send(frame(Some(139), ChildSessionUpdated));
        events.send(frame(Some(140), ChildSessionUpdated));
        events.send(state);
        let reset = frame(None, Error);
        events.send(reset.clone());
        let mut received = initial;
        for _ in 0..5 {
            received.push(live.next_sse_frame().await.unwrap());
        }
        let expected = if resume { 137..=141 } else { 138..=141 };
        assert_eq!(
            received
                .iter()
                .filter_map(|item| item.seq)
                .collect::<Vec<_>>(),
            expected.collect::<Vec<_>>()
        );
        let unsequenced = received
            .iter()
            .filter(|item| item.seq.is_none())
            .map(|item| &item.id)
            .collect::<Vec<_>>();
        assert_eq!(unsequenced, [&private.id, &reset.id]);
    }
}

#[tokio::test]
async fn replay_watermark_does_not_hide_a_lagged_receiver() {
    use StandardFrameType::SessionState;
    let events = LiveDelivery::new(1);
    let mut live = events.scoped("parent");
    let last = frame(Some(9), SessionState);
    live.record_replay(std::slice::from_ref(&last));
    events.send(last);
    events.send(frame(Some(10), SessionState));
    assert!(matches!(
        live.next_sse_frame().await,
        Err(tokio::sync::broadcast::error::RecvError::Lagged(1))
    ));
}
