# Real-process local harness benchmarks

Run on Linux with Python 3.11+ (standard library only). This runner launches the actual Norte Code executable as a foreground RAEP service and as separate clients. The actual stores, file reader, runtime, HTTP and terminal renderer execute. Only model inference is replaced by a deterministic HTTP/SSE responder bound to loopback. The test is **not** a measure of model quality, provider latency, cache pricing, or Terminal-Bench solve rate.

From the checkout:

```sh
cargo build --offline --locked -p norte-code-cli --bin norte
python3 -B tools/benchmark-harness/run.py \
  --binary "${CARGO_TARGET_DIR:-target}/debug/norte" \
  --out benchmarks/runs/my-sqlite-run
```

Use a fresh output directory for every run. Select `--backend jsonl` for a second durable backend; use `--iterations 2 --cases session_fanout store_restart` for a quick storage check. Default plan: [local-v1.json](workloads/local-v1.json). No live-provider mode, keys or external network needed. The temp workspace and HOME/XDG state, CLI config, port and DB are private to each run. Do not substitute a URL or a running service.

| Workload | Correctness oracle |
| --- | --- |
| raep_turn | Independent controller opens an actual event stream, submits a turn and verifies its text delta and terminal state; measures first delta after acceptance. |
| plain_turn | Headless client receives the exact scripted answer. |
| repo_repair | Real write tool changes a broken Python repository fixture; an offline independent oracle must fail before the turn and pass five inputs after it. The proposed patch is scripted, not model-generated. |
| tool_read | Real read tool returns a seeded value present only in the workspace file; the model fixture echoes only content it actually got. |
| parallel_turns | All simultaneous, separate CLI sessions return the right answer. |
| cancel_turn | After the fixture opens its SSE response, cancellation must be acknowledged and the same turn must emit a terminal cancellation. |
| cancel_before_headers | Same oracle, but the fixture withholds HTTP response headers. The provider is not allowed to complete before cancellation. |
| recovery | A real turn survives graceful service shutdown/restart; a resumed session sends preceding history to the model. |
| history_pages | Page traversal observes every seeded prompt once, with a moving cursor and enforced page limit. |
| tui_first_frame | Actual client emits a recognizable UI frame on a 110×32 PTY; not a pixel or sustained FPS test. |
| session_fanout | Real concurrent REST session creations produce distinct persisted IDs visible in the listing. |
| store_restart | A created session remains listable after server restart, independently of generation. |

**Interpreting results.** `metadata.json` pins binary SHA-256, checkout, tracked Rust/manifest diff, workload seed/version/hash, host kernel/architecture, CPU allowance and Python version. The working binary is not automatically certified from that checkout: build it first. `samples.jsonl` contains every attempt, including failed samples. `summary.json` gives successful/attempted counts and nearest-rank p50/p95 for **successful runs**; compare pass rate first. Throughput is completed turns divided by elapsed wall time of those samples, including client setup. For three-way concurrency, one sample measures the full group. Five iterations give smoke-level timing, not a stable p95. Use 30+ on a quiet machine for comparative claims. SQLite and JSONL measurements are independent.

Service RSS and high-water RSS (KiB), CPU ticks and thread counts are OS snapshots around each sample; high-water is process-wide, not an allocation attributed to one turn. CPU tick deltas are meaningful only when `same_process` is true. Provider request lengths and message counts are directly measured at loopback. No local token approximation, synthetic cache hits, model scores or billing statistics are produced. TUI startup is separated from rendering quality; SIGTERM recovery is graceful, not a power-loss test. The machine may be running other jobs.

For a per-frame cancellation trace, run `python3 -B tools/benchmark-harness/cancel_probe.py --binary /path/to/norte --out /tmp/new-trace.json`. It records the original and follow-up turn IDs, elapsed time to each terminal state, and whether the same session can accept another prompt three seconds after cancellation.

The runner uses fixed prompts and a seeded schedule, not wall-clock seed. Build artifacts, compiler caches and third-party Terminal-Bench adapters are untouched. `tools/app-smoke` remains the separate protocol smoke driver.

Compare two matched runs: `python3 tools/benchmark-harness/compare.py BASELINE CANDIDATE`. It suppresses latency ratios for failed or unmatched workloads. A ratio below 1 indicates a lower observed median, not statistical significance.

## SDK transport, model and client stream timing

```sh
cargo build --locked -p norte-code-cli --bin norte
cargo build --locked -p norte-code-raep --example otel_bench_host --features otel
python3 -B tools/benchmark-harness/otel_phases.py \
  --binary "${CARGO_TARGET_DIR:-target}/debug/norte" \
  --host "${CARGO_TARGET_DIR:-target}/debug/examples/otel_bench_host" \
  --out benchmarks/runs/my-otel-phases
```

Each sample starts the production RAEP server in an isolated temporary home, with the
host's `VendorModels.with_telemetry` injected at composition. The benchmark-only
instrument provider captures **only** the three scalar SDK histograms; it exports
neither traces nor attributes, payloads, prompts or credentials. The normal CLI
and service have no exporter. The Responses fixture sends a lifecycle frame,
nonempty synthetic reasoning, and delayed visible text over real loopback HTTP.
It withholds visible text in the cancellation case. No external inference occurs.

The three clocks are **not interchangeable**:

* `sdk_transport_ms`: SDK `OtelTransport` times from its send to headers, first
  nonempty body chunk (which may contain no output), and finalization of the body.
* `model_ledger_ms`: integer milliseconds from the service's model call to its
  first decoded output, first visible text and completion or cancellation.
  An extra reconstructed history row, when present, is counted separately; it
  is not another measured request.
* `first_client_*_ms`: from issuing the RAEP input command to observing the
  first nonempty decoded delta or visible text in the client. This includes
  admission, buffering and delivery. The headless sample instead checks the
  actual CLI's final answer. These clocks do not estimate tokens per second.

One fixture POST, one measured ledger row and one observation of each transport
metric are required. Cancellation after reasoning must report no visible model or
client timestamp. Timings depend on the local machine, so CI checks the order
and correctness of events, **not** a fixed latency budget.

## Recorded results

**Streaming phases:** [opt-in SDK transport, host ledger and client observations: 27/27](runs/otel-phases-20261209/README.md).

**Storage and cancellation:** [fixed SQLite 60/60 and JSONL 9/9](runs/sqlite-cancel-fix-20261209/README.md).

**Earlier diagnostics:** [pre-fix SQLite 50/60](runs/sqlite-integrated-20261209/README.md), [JSONL store cross-check](runs/jsonl-integrated-20261209/summary.json), and [earlier JSONL/PTY smoke](runs/jsonl-storage-pty-20261209/README.md). Historical failures are kept separately; do not combine them into the current score.
