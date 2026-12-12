//! Bounded cross-store journal measurement. Latency is diagnostic, not a CI threshold.
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use norte_code_core::replay::{ReplayError, ReplayFrame, ReplayJournal};
use norte_code_store_jsonl::JsonlReplayJournal;
use norte_code_store_memory::MemoryReplayJournal;
use norte_code_store_sqlite::{SqliteError, SqliteStore};
use raep_types::{Envelope, FrameType, StandardFrameType};
use tokio::sync::Barrier;

const CAP: u64 = 8 << 20;
const EDGE: usize = 8;

#[derive(Debug, thiserror::Error)]
enum ScaleError {
    #[error(transparent)]
    Journal(#[from] ReplayError),
    #[error(transparent)]
    Sqlite(#[from] SqliteError),
    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Depth(#[from] std::num::ParseIntError),
    #[error("missing measurement samples")]
    Samples,
}

fn frame(session: &str, seq: u64) -> ReplayFrame {
    let mut envelope = Envelope::new(
        FrameType::Standard(StandardFrameType::TokenDelta),
        serde_json::json!({ "delta": "replay-café", "channel": "text" }),
        0,
    );
    session.clone_into(&mut envelope.session_id);
    envelope.seq = Some(seq);
    ReplayFrame {
        session: session.to_owned(),
        envelope,
    }
}

fn percentiles(mut values: Vec<Duration>) -> Result<(u128, u128), ScaleError> {
    values.sort_unstable();
    let rank = |p: usize| {
        let index = values
            .len()
            .saturating_mul(p)
            .div_ceil(100)
            .saturating_sub(1);
        values
            .get(index)
            .map(Duration::as_nanos)
            .ok_or(ScaleError::Samples)
    };
    Ok((rank(50)?, rank(95)?))
}

async fn run(
    name: &str,
    journal: Arc<dyn ReplayJournal>,
    width: usize,
    depth: usize,
) -> Result<(), ScaleError> {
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
                journal.append(&frame).await?;
                appends.push(start.elapsed());
                if seq <= EDGE as u64 || seq > (depth as u64).saturating_sub(EDGE as u64) {
                    let start = Instant::now();
                    let window = journal.after(&session, seq.saturating_sub(1)).await?;
                    tails.push(start.elapsed());
                    assert_eq!(window.frames, [frame]);
                    assert!(!window.meta.truncated);
                }
            }
            // Read a strict prefix with a nonzero limit, then continue at its last frame.
            let one = std::num::NonZeroUsize::MIN;
            let first = journal.after_bounded(&session, 0, one).await?;
            assert_eq!(first.frames.len(), 1);
            assert_eq!(first.meta.to_seq, Some(1));
            assert_eq!(first.frames.first().and_then(ReplayFrame::seq), Some(1));
            assert!(!first.meta.truncated);
            let next = journal
                .after_bounded(&session, first.meta.to_seq.unwrap_or_default(), one)
                .await?;
            assert_eq!(next.frames.len(), 1);
            assert_eq!(next.frames.first().and_then(ReplayFrame::seq), Some(2));
            let last = journal.after_bounded(&session, depth as u64, one).await?;
            assert_eq!(last.frames, [] as [ReplayFrame; 0]);
            assert_eq!(last.meta.to_seq, Some(depth as u64));
            let window = journal.after(&session, 0).await?;
            assert_eq!(window.frames.len(), depth);
            assert!(window.frames.iter().enumerate().all(
                |(n, f)| f.session == session && f.seq() == Some((n as u64).saturating_add(1))
            ));
            Ok::<_, ReplayError>((appends, tails))
        });
    }
    let mut measurements = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    while let Some(result) = lanes.join_next().await {
        let (appends, reads) = result??;
        let [early_appends, late_appends, early_suffix, late_suffix] = &mut measurements;
        assert_eq!(appends.len(), depth);
        assert_eq!(reads.len(), EDGE.saturating_mul(2));
        early_appends.extend_from_slice(appends.first_chunk::<EDGE>().ok_or(ScaleError::Samples)?);
        late_appends.extend_from_slice(appends.last_chunk::<EDGE>().ok_or(ScaleError::Samples)?);
        early_suffix.extend_from_slice(reads.first_chunk::<EDGE>().ok_or(ScaleError::Samples)?);
        late_suffix.extend_from_slice(reads.last_chunk::<EDGE>().ok_or(ScaleError::Samples)?);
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
        let (p50, p95) = percentiles(samples)?;
        eprintln!("replay-scale,{name},{width},{depth},{stage},{n},{p50},{p95}");
    }
    journal.clear().await?;
    assert_eq!(journal.total().await?, (0, 0));
    Ok(())
}

async fn exercise(root: &Path, depth: usize) -> Result<(), ScaleError> {
    let sqlite = SqliteStore::open(root.join("sessions.db")).await?;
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
            run(name, Arc::clone(&store), width, depth).await?;
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replay_scale_keeps_tail_and_full_windows_exact() -> Result<(), ScaleError> {
    let root = std::env::temp_dir().join(format!("norte-replay-scale-{}", uuid::Uuid::new_v4()));
    let depth = std::env::var("NORTE_BENCH_REPLAY_FRAMES")
        .ok()
        .map(|value| value.parse())
        .transpose()?
        .unwrap_or(32);
    assert!((16..=8192).contains(&depth), "depth 16..8192");
    let result = exercise(&root, depth).await;
    let cleanup = std::fs::remove_dir_all(root);
    result?;
    cleanup?;
    Ok(())
}
