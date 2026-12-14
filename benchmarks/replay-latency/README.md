# Journal, observer and terminal latency

These are two complementary measurements, not one timeline. Neither sends real prompts to an external model. Keep the binary and fixture hashes with each receipt; a runner's Git HEAD is not the binary's build provenance.

## Journal port

The native cross-store test uses the actual memory adapter, JSONL files and a file-backed SQLite WAL database. With the same small UTF-8 delta and 8 MiB/session retention, one session or three synchronized independent sessions each append the chosen number of frames. In each lane it samples all first/last eight appends and one-frame suffix reads; after the run it verifies the entire stream, including session identity and sequence. It reports nearest-rank p50/p95 in nanoseconds, not a speed gate. A tiny default depth keeps the correctness test in CI; choose a depth of 16–8192 explicitly for measurements.

```sh
NORTE_BENCH_REPLAY_FRAMES=512 cargo test --locked -p norte-code-store-sqlite \
  --test replay_scale -- --nocapture
```

The output columns prefixed by `replay-scale` are backend, concurrent sessions, depth per session, stage, sample count, p50 ns, p95 ns. Times include async adapter scheduling and the backend operation. They do **not** measure inference, a saturated host writer queue, SSE or the TUI. Different backends make different durability/retention promises; do not rank them from a single run. JSONL still verifies every retained line when resuming or finding a last sequence: it does not silently skip corruption to report a faster suffix lookup. See also the native replay tests for transactional failures, byte accounting, rotation and damaged files; the timing fixture does not force corruption or rotation.

The [sample CSV](store-512.csv) and [build receipt](store-512.json) came from one unoptimized local run (6,144 frames, 24 rows, uncontrolled host load). At width one, median one-frame suffix time from the first to last eight reads was 0.29 → 11.89 ms in JSONL, 0.89 → 0.96 ms in SQLite and 0.006 → 0.030 ms in memory. These are within-run diagnostics, not measured improvements over the earlier binary or a general backend ranking.

A future JSONL index would need an explicit contract. Byte offsets and a startup checksum alone do not detect corruption earlier in the file on every read. Without changing the contract, a verified index could be used within a trusted immutable segment whose integrity remains attested, but not to assume mutable file bytes are unchanged across external writes or restart. Any segment/index design must handle interrupted publication, misplaced/deleted segments, untrusted offsets and replay boundaries. Until then, scans report corruption rather than skipping it.

## Actual terminal

Linux, Python 3.11+ and tmux are required. The runner launches a private tmux server and the real CLI TUI against a temporary service configured to use a deterministic loopback provider. It never attaches to the user's running terminal, service or profile. A render witness is a unique response marker **not contained in the prompt**, observed in tmux's decoded screen cells. Raw ANSI bytes, an event queued in the client, and a private server log are not treated as renders.

```sh
python3 -B benchmarks/replay-latency/terminal.py \
  --binary /path/to/verified/norte --backend sqlite --width 3 --rounds 16 \
  --warm ready --observer peer --out /tmp/norte-pty-unique.jsonl
```

Use a fresh output file each time. Vary `--backend memory|jsonl|sqlite`, `--width 1|3`, and `--observer peer|none`; `--rounds` is bounded at 128. Width 3 adds two ordinary independent RAEP sessions, not child agents. The overlap count is measured, not assumed. Compare `--warm visible` (submit after the warmup response appears) against `--warm ready` (also wait for the TUI's ready status; this is the UI's indication, not an internal admission permit). There are no retries. Each group has one warmup and cumulative history. A timeout ends the group: later turns are unmeasured, not additional failures.

All timestamps come from the same workstation's monotonic clock. The fixture timestamp is **before** the provider-side write of the matching delta, not the host's receipt. With an independent observer, the client timestamps data-line receipt and verifies the terminal event matches the delta's opaque turn ID. The TUI observation is an upper bound, with a 15 ms polling sleep plus the tmux command and scheduling overhead. The observer is not the TUI's SSE connection: subtracting its times from screen times does not isolate event-fold cost. With no observer, no wire-terminal time is claimed. Journal enqueue, fsync, host wakeup and frame application are not independently timed by this probe.

Run the same fixture and options on binaries built from the pre-change revision and candidate under matching profiles. Prefer an otherwise quiescent machine, alternate comparisons and report raw rows, sample sizes and timeouts before summarizing percentages. An installed binary of unknown origin is diagnostic only. Compare provider ledger or SDK OTel timing separately where useful; do not infer provider latency from local service, disk or screen observations.

To reproduce an autonomous continuation, run `python3 -B benchmarks/replay-latency/autonomous.py --binary /path/to/verified/norte --mode live`, then run the same command with `--mode detached`. Both start a fresh SQLite service and a private tmux TUI. A local provider requests one real child via `spawn_agent` and holds its reply until the first parent turn completes on screen. The detached case closes both clients before releasing the child, verifies the continuation in storage, resumes SSE and opens the exact session in a fresh TUI to check **both parent replies**. An observer attachment is sufficient to read. Add `--takeover` in detached mode to hold the controller seat with a fixture peer **after** the autonomous turn finishes. The TUI must reopen as an observer, recover both replies, take control explicitly with Alt+C and complete a harmless extra turn. JSON lines on stdout record the binary hash, sequence, turn identity, role and gates reached. A failure returns nonzero; these are correctness checks, not latency or capacity measurements.

The Linux CI gate uses `--mode detached --orchestration --takeover` to
exercise the bundled `session-orchestration` plugin rather than the legacy
`spawn_agent` tool. The fixture holds the real child before it replies and
disconnects the terminal and SSE reader before release. It compares the
durable parent continuation with the resumed event stream, checks both
replies in a reopened observer terminal, then requires explicit takeover
and checks the exact next prompt at the loopback model. The local binary
`58e0c677b8ef9e76c465429d576880ddcc871d7518573050121f011a83663342`
passed this gate and the same plugin's live control. This covers an already
admitted child, not a waiting queue, fairness, or host restart.

`python3 -B benchmarks/replay-latency/mixed_sessions.py --binary /path/to/norte --backend sqlite --iterations 3` checks cross-session progress. The local model fixture holds one accepted inference until a separate real session receives its exact answer and terminal event. Each sample uses a fresh service: there are always two real controllers, plus no other client or one paused SSE reader on either session. Results distinguish command-to-observed-delta from fixture-before-socket-write to client-observed-delta. There is no proof here that a kernel socket buffer filled, that a disk writer was blocked, or that the server did or did not broadcast internally to every subscriber. Use server-side counters or controlled writer tests for those questions.

For actual JSONL rotation costs run `cargo test --locked -p norte-code-store-jsonl --test replay_rotation_cost -- --ignored --nocapture`. Each raw row contains one synced append at a 4/16/64 KiB retention cap. The oracle examines the file length before/after, identifies which appends compacted it, and checks the retained sequence on each rotation; serialization for the fixture and metadata/readback are outside the timed interval. Compare rotating with adjacent non-rotating appends. The observed threshold and duration do not establish a complexity bound or simulate power loss.
