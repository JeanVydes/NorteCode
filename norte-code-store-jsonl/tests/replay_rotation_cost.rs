//! Opt-in diagnostic: identify actual rotations by on-disk byte changes. No test-only store hooks.
use norte_code_core::replay::{ReplayFrame, ReplayJournal};
use norte_code_store_jsonl::JsonlReplayJournal;
use raep_types::{Envelope, FrameType};
use std::time::Instant;

#[tokio::test]
#[ignore = "file-backed fsync/rotation measurement; run on an idle local disk"]
async fn replay_rotation_observations() -> Result<(), Box<dyn std::error::Error>> {
    let temp = std::env::temp_dir().join(format!("norte-rotation-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&temp)?;
    let result = measure(&temp).await;
    std::fs::remove_dir_all(temp)?;
    result
}

async fn measure(root: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    println!("rotation,cap_bytes,seq,previous_bytes,frame_bytes,result_bytes,rotated,append_ns");
    for cap in [4096_u64, 16384, 65536] {
        let folder = root.join(cap.to_string());
        let journal = JsonlReplayJournal::open(&folder, cap);
        let mut previous = 0_u64;
        let mut rotations = 0_u8;
        // Record two rotations and the non-rotating appends leading up to them.
        for seq in 1_u64..=1024 {
            let mut envelope = Envelope::new(
                FrameType::Extension("rotation-probe".into()),
                serde_json::json!({"text": "á".repeat(96)}),
                0,
            );
            envelope.session_id = "probe".into();
            envelope.seq = Some(seq);
            let frame_bytes = u64::try_from(serde_json::to_vec(&envelope)?.len())?
                .checked_add(1)
                .ok_or("frame plus newline exceeds u64")?;
            let frame = ReplayFrame {
                session: "probe".into(),
                envelope,
            };
            let start = Instant::now();
            journal.append(&frame).await?;
            let elapsed = start.elapsed().as_nanos();
            let bytes = std::fs::metadata(folder.join("probe.jsonl"))?.len();
            let projected = previous
                .checked_add(frame_bytes)
                .ok_or("projected journal size exceeds u64")?;
            let rotated = bytes < projected;
            assert!(bytes <= cap);
            assert_eq!(rotated, projected > cap);
            println!("rotation,{cap},{seq},{previous},{frame_bytes},{bytes},{rotated},{elapsed}");
            if rotated {
                rotations = rotations
                    .checked_add(1)
                    .ok_or("rotation counter overflowed")?;
                let tail = journal
                    .after("probe", seq.checked_sub(1).ok_or("sequence below one")?)
                    .await?;
                assert_eq!(tail.frames.last().and_then(ReplayFrame::seq), Some(seq));
                if rotations == 2 {
                    break;
                }
            }
            previous = bytes;
        }
        assert_eq!(rotations, 2);
    }
    Ok(())
}
