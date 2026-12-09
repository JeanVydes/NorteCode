# Transcript window baseline

This measures the current service operation behind RAEP history pages, not terminal rendering, the network, or model latency. It opens a temporary file-backed SQLite database for each workload, stores alternating user/assistant messages containing 512 bytes of text, and calls the real `Service::transcript_candidates` with a 16-row target. The timer excludes graph creation, seeding and directory setup. Each series discards its first traversal and prints the five warm observations and their median. There is no remote service or credential.

```sh
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test --locked --offline -j1 -p norte-code-agent --lib \
  transcript_window_scaling_baseline -- --ignored --nocapture --test-threads=1
```

The service supplies one earlier visible row as a continuation witness; the RAEP page excludes that witness. A turn-based cursor cannot split a single large turn without losing part of it. Requesting 16 rows can therefore return 1,024 public items if all belong to one turn.

## Observations

[Raw warm samples](sqlite-baseline.csv) on one Linux workstation, file-backed SQLite, debug test build with symbols/incremental compilation off. The same 16-row target took 13.3 ms median at 512 two-row-turn nodes and 91.3 ms at 4,096 nodes on the newest page; a middle cursor took 13.2 and 73.5 ms respectively. With 2,048 nodes divided among two 1,024-row turns the newest window returned 1,025 candidates and took 584.6 ms. Other builds could run on the workstation; these are five-sample diagnostics, not latency guarantees. They confirm that a small nominal page does not bound either the full-index work or the response size.

## Recommended migration, not implemented by this benchmark

1. Keep legacy turn-ID pagination until a client negotiates an opaque cursor that can resume inside a node (part position and, for very large text parts, a bounded fragment offset). Enforce both row and serialized-byte budgets. A single unsplittable item should produce an explicit size error and a supported retrieval path, never silent truncation.
2. Bind a cursor to the logical session, graph branch/revision and inclusion of rewound history. Preserve stable item IDs and the chosen snapshot across appends. When rewind or compaction invalidates that snapshot, return a typed stale-cursor result instead of silently restarting or skipping a branch.
3. Store a seekable index of immutable node/turn relationships per conversation and query it backwards in bounded chunks. Index imported and injected entries without fabricating turn identities. Treat retained rewind branches separately; do not clone their full message bodies from the session row just to serve one page.
4. Backfill or rebuild the derived index for old stores, then test reconstructed legacy vs new pages across memory, JSONL and SQLite. Check the concatenation of all new pages for no gaps, duplicates or partial-turn loss across forks, compaction, rewind and oversized multi-part items. Re-run the fixture for newest, previous and deep pages, with work counters in addition to elapsed time.

## Opt-in v2: one turn across 64 item pages

The item-window pilot implements within-node continuation, an active graph snapshot and hard response item/byte limits. For a reproducible correctness check and a single diagnostic timing per store:

```sh
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test --locked --offline -j1 -p norte-code-agent --lib \
  v2_history_window -- --nocapture --test-threads=1
```

This imports **one** turn containing 1,024 distinct 512-byte text rows, using memory or a new temporary JSONL/SQLite graph and directory. After the first page it checks that a foreign session cannot use its continuation and appends a newer item to the original graph. Reconstructing the original snapshot requires exactly 64 pages of 16 items each. The test compares all original texts in order, checks the serialized response budget, and excludes the new item. Separate cases cover within-node continuation, escaped text binding the byte budget first, an indivisible oversized item, rewind and compaction.

One debug build on the Linux workstation, 2026-12-09. Times in microseconds, not medians:

| Store | Items | Pages | Largest page (items) | First page | Complete walk incl. append & scope check |
|---|---:|---:|---:|---:|---:|
| Memory | 1,024 | 64 | 16 | 1,491 | 126,091 |
| File JSONL | 1,024 | 64 | 16 | 3,524 | 185,453 |
| File SQLite | 1,024 | 64 | 16 | 15,503 | 1,131,648 |

These timings exclude the initial import and include serialization for the size assertion. They do not measure HTTP, a live model, terminal rendering, or concurrent clients. The graph and timed operations differ from the v1 benchmark above; this is not a latency speedup claim. V2 bounds the response, not the ancestry ID scan, storage reads, or peak memory for a single large stored node. Archived rewind rows and fragments of an oversized part still use legacy history/export. The legacy TUI is not switched to this opt-in API.
