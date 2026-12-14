# After fixing cancellation: SQLite 60/60, JSONL 9/9

All 12 workloads passed five times on SQLite; the same executable passed three repetitions each of durable recovery, history traversal and repository repair on [JSONL](../jsonl-cancel-fix-20261209/summary.json). Model answers were replayed locally, but the binary, filesystem tools, CLI, RAEP transport, stores and PTY were real. The signed-in account and real providers were not used.

The [previous executable](../sqlite-integrated-20261209/README.md) passed 50/60: it accepted cancellation but reported successful completion in all ten cancellation cases. With the fix, every cancellation produced the correct terminal state for the original turn. The independent [per-frame trace](cancel-trace.json) confirms `CANCELLED/cancelled` and proves another turn was admitted on the same session three seconds later, before the stalled provider fixture was released. Median request-to-terminal latency: **18.1 ms before provider response headers; 16.6 ms during the stream**.

| SQLite workload | Passed | Median ms | Observed p95 ms |
| --- | ---: | ---: | ---: |
| cancel_before_headers | 5/5 | 206.9 | 218.3 |
| cancel_turn | 5/5 | 207.5 | 267.2 |
| history_pages | 5/5 | 1009.3 | 1122.5 |
| parallel_turns | 5/5 | 603.8 | 682.9 |
| plain_turn | 5/5 | 337.2 | 355.9 |
| raep_turn | 5/5 | 245.5 | 292.0 |
| recovery | 5/5 | 723.6 | 748.4 |
| repo_repair | 5/5 | 389.1 | 419.8 |
| session_fanout | 5/5 | 80.3 | 91.6 |
| store_restart | 5/5 | 148.1 | 173.1 |
| tool_read | 5/5 | 358.1 | 485.5 |
| tui_first_frame | 5/5 | 124.5 | 128.3 |

Table timings include complete workload setup/teardown inside the sample; for cancellation they are **not** the narrower request-to-terminal interval above. The direct RAEP first-delta median after command acknowledgment was 108.1 ms. Measured on a shared Linux workstation with concurrent compilation; no general latency or production throughput claim. With five repetitions the observed p95 is the largest sample.

Binary SHA-256: `1569f3d3df1b9fd4222c53bf85aba777030b8ac3b4b2bb721b5bf299f9087268`. See [metadata](metadata.json), [raw samples](samples.jsonl), [run summary](summary.json) and the [reproduction instructions](../../README.md). No speedup ratio is claimed between different executable/runner digests.
