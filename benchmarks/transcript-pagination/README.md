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
