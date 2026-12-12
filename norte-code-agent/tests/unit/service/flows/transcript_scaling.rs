//! Isolated local SQLite measurement of the current public history-page service path.
use super::*;
use std::time::Instant;

#[tokio::test]
#[ignore = "manual SQLite transcript scaling measurement, prints timings"]
async fn transcript_window_scaling_baseline() {
    const ROW_LIMIT: usize = 16;
    for (count, width) in [(512_usize, 2_usize), (4096, 2), (2048, 1024)] {
        let root = std::env::temp_dir().join(format!("norte-transcript-{}", uuid::Uuid::new_v4()));
        let store = Arc::new(
            SqliteStore::open(root.join("history.db"))
                .await
                .expect("SQLite"),
        );
        let service =
            persistent_scripted_service(spec("scripted"), scripted_model(), store.clone()).await;
        let key = service.create_session(None).await.expect("session");
        let (id, _, _) = service.require_record(&key).expect("record");
        let state = store.load(id).await.expect("state");
        let mut head = state.head;
        let mut nodes = Vec::with_capacity(count);
        let mut boundaries = Vec::new();
        let payload = "x".repeat(512);
        for index in 0..count {
            let node = crate::runtime::Node::message(
                if index % 2 == 0 {
                    Message::user(&payload)
                } else {
                    Message::assistant(&payload)
                },
                head,
            );
            head = Some(node.id);
            nodes.push(node);
            if (index + 1) % width == 0 {
                boundaries.push(crate::service::session_record::TurnBoundary {
                    public_id: None,
                    turn: ((index + 1) / width) as u64,
                    session: id,
                    head,
                });
            }
        }
        let turns = boundaries.len() as u64;
        store
            .commit(crate::runtime::Commit {
                session_id: id,
                expected_version: Some(state.version),
                nodes,
                head,
                phase: crate::runtime::Phase::Idle,
                turn: turns,
                metadata: None,
            })
            .await
            .expect("seed");
        service
            .sessions
            .require_mut(&key, |r| {
                r.durable.turn_boundaries = boundaries;
                r.live.last_turn = turns;
            })
            .expect("seed boundaries");
        service.persist(&key).await.expect("persist");
        for cursor in [None, Some(turns / 2 + 1)] {
            let mut times = Vec::new();
            let mut rows = 0;
            for sample in 0..6 {
                let before = Instant::now();
                let (window, known) = service
                    .transcript_candidates(&key, cursor, ROW_LIMIT)
                    .await
                    .expect("history page");
                let elapsed = before.elapsed().as_micros();
                assert!(known);
                rows = window.len();
                if sample > 0 {
                    times.push(elapsed);
                } // discard the first traversal
            }
            if cursor.is_none() {
                assert_eq!(rows, width.max(ROW_LIMIT) + 1);
            }
            times.sort_unstable();
            println!(
                "nodes={count} rows_per_turn={width} before={cursor:?} limit={ROW_LIMIT} rows_including_witness={rows} median_us={} samples_us={times:?}",
                times[times.len() / 2]
            );
        }
        drop(service);
        drop(store);
        std::fs::remove_dir_all(root).expect("remove benchmark fixture");
    }
}
