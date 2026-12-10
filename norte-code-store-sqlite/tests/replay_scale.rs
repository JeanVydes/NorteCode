//! Bounded cross-store journal measurement. Latency is diagnostic, not a CI threshold.
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use norte_code_core::replay::{ReplayFrame, ReplayJournal};
use norte_code_store_jsonl::JsonlReplayJournal;
use norte_code_store_memory::MemoryReplayJournal;
use norte_code_store_sqlite::SqliteStore;
use raep_types::{Envelope, FrameType, StandardFrameType};
use tokio::sync::Barrier;

const CAP: u64 = 8 << 20;

fn frame(session: &str, seq: u64) -> ReplayFrame {
    let mut envelope = Envelope::new(
        FrameType::Standard(StandardFrameType::TokenDelta),
        serde_json::json!({ "delta": "replay-café", "channel": "text" }),
        0,
    );
    envelope.session_id = session.to_owned();
    envelope.seq = Some(seq);
    ReplayFrame {
        session: session.to_owned(),
        envelope,
    }
}

fn percentiles(mut values: Vec<Duration>) -> (u128, u128) {
    values.sort_unstable();
    let rank = |p: usize| {
        values[values
            .len()
            .saturating_mul(p)
            .div_ceil(100)
            .saturating_sub(1)]
        .as_nanos()
    };
    (rank(50), rank(95))
}

async fn run(name: &str, journal: Arc<dyn ReplayJournal>, width: usize, depth: usize) {
    let barrier = Arc::new(Barrier::new(width));
    let mut lanes = tokio::task::JoinSet::new();
    for i in 0..width {
        let journal = Arc::clone(&journal);
        let barrier = Arc::clone(&barrier);
        lanes.spawn(async move {
            let session = format!("scale-{width}-{i}");
            barrier.wait().await;
            let mut appends = Vec::with_capacity(depth);
            let mut tails = Vec::new();
            for seq in 1..=depth as u64 {
                let frame = frame(&session, seq);
                let start = Instant::now();
                journal.append(&frame).await.expect("append");
                appends.push(start.elapsed());
                if seq <= 8 || seq > (depth as u64).saturating_sub(8) {
                    let start = Instant::now();
                    let window = journal
                        .after(&session, seq.saturating_sub(1))
                        .await
                        .expect("last frame");
                    tails.push(start.elapsed());
                    assert_eq!(window.frames, [frame]);
                    assert!(!window.meta.truncated);
                }
            }
            let window = journal.after(&session, 0).await.expect("full window");
            assert_eq!(window.frames.len(), depth);
            assert!(window.frames.iter().enumerate().all(
                |(n, f)| f.session == session && f.seq() == Some((n as u64).saturating_add(1))
            ));
            (appends, tails)
        });
    }
    let mut measurements = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    while let Some(result) = lanes.join_next().await {
        let (appends, reads) = result.expect("join");
        let count = 8;
        measurements[0].extend_from_slice(&appends[..count]);
        measurements[1].extend_from_slice(&appends[depth.saturating_sub(count)..]);
        measurements[2].extend_from_slice(&reads[..count]);
        measurements[3].extend_from_slice(&reads[count..]);
    }
    for (stage, samples) in [
        "append_first8",
        "append_last8",
        "suffix_first8",
        "suffix_last8",
    ]
    .into_iter()
    .zip(measurements)
    {
        let n = samples.len();
        let (p50, p95) = percentiles(samples);
        eprintln!("replay-scale,{name},{width},{depth},{stage},{n},{p50},{p95}");
    }
    journal.clear().await.expect("clear");
    assert_eq!(journal.total().await.expect("empty"), (0, 0));
}

async fn exercise(root: &Path, depth: usize) {
    let sqlite = SqliteStore::open(root.join("sessions.db"))
        .await
        .expect("sqlite");
    let stores: [(&str, Arc<dyn ReplayJournal>); 3] = [
        ("memory", Arc::new(MemoryReplayJournal::new(CAP))),
        (
            "jsonl",
            Arc::new(JsonlReplayJournal::open(root.join("jsonl"), CAP)),
        ),
        ("sqlite", Arc::new(sqlite.replay(CAP))),
    ];
    for (name, store) in stores {
        for width in [1, 3] {
            run(name, Arc::clone(&store), width, depth).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replay_scale_keeps_tail_and_full_windows_exact() {
    let root = std::env::temp_dir().join(format!("norte-replay-scale-{}", uuid::Uuid::new_v4()));
    let depth = std::env::var("NORTE_BENCH_REPLAY_FRAMES")
        .ok()
        .map_or(32, |value| value.parse().expect("numeric depth"));
    assert!((16..=8192).contains(&depth), "depth 16..8192");
    exercise(&root, depth).await;
    std::fs::remove_dir_all(root).expect("remove fixture");
}
