# Concurrent turn and release pilot

A closed-loop RAEP client drives the real Norte Code service, one pre-created session and one persistent controller per lane. Each session warms with one turn; workers then start together and issue four correlated turns per lane, with no retry, pause, or queueing. The next input is issued only after the previous turn’s **matching** terminal state and complete scripted text have been observed. No original checkout, external provider, real key, model, or network exporter is used.

## Observed failure (2026-12-09)

On the captured binary, observing a terminal SSE event was **not always sufficient to immediately admit the next command**. The service returned HTTP 409 with RAEP code `SESSION_BUSY` on 19 commands, across normal work and the separate cancellation/reuse sequence. Every measured failure was an explicit rejection from the service, not an unexpected model reply. This is an observed admission gap; the benchmark cannot identify its cause or say that a particular database causes it. Each failed lane stops; later planned turns on that lane are **not attempted**, not counted as failures or completions.

The test process used the exact copied CLI binary SHA-256 `1d8643f3206fc775a5fe029e2cec0e1aa106bf24af62102f41291a59f42172f7`. The observed working checkout was **dirty**, based on `2c2141603ca38854da8bf8d4121a9568aef7a858`. The binary is not attributed to that commit alone. Load and compile jobs on the workstation were not controlled; this is one diagnostic pass, not a baseline comparison or a release gate for speed.

| Store | Lanes (observed peak*) | Correct / attempted / planned | End-to-end p50 / p95 (ms) | Correct turns/s |
| --- | ---: | ---: | ---: | ---: |
| memory | 1 (1) | 0 / 1 / 4 | n/a | 0.00 |
| memory | 4 (4) | 16 / 16 / 16 | 134.7 / 138.1 | 29.46 |
| memory | 8 (8) | 31 / 32 / 32 | 276.9 / 313.8 | 28.72 |
| memory | 16 (16) | 64 / 64 / 64 | 546.3 / 743.8 | 28.51 |
| jsonl | 1 (1) | 4 / 4 / 4 | 144.5 / 163.1 | 6.66 |
| jsonl | 4 (4) | 16 / 16 / 16 | 142.5 / 172.2 | 26.83 |
| jsonl | 8 (8) | 32 / 32 / 32 | 282.9 / 330.8 | 27.46 |
| jsonl | 16 (16) | 64 / 64 / 64 | 645.5 / 881.9 | 22.64 |
| sqlite | 1 (1) | 4 / 4 / 4 | 161.5 / 168.7 | 6.16 |
| sqlite | 4 (4) | 16 / 16 / 16 | 375.3 / 445.4 | 10.24 |
| sqlite | 8 (8) | 20 / 24 / 32 | 397.1 / 713.5 | 10.86 |
| sqlite | 16 (16) | 33 / 45 / 64 | 698.5 / 1319.6 | 12.41 |

*Overlap of client-observed turn intervals, not a measurement of concurrently running model calls. Latencies are nearest-rank among successful measured turns only. Throughput counts correct turns over the full measured group wall time, including failed attempts. Small samples and prematurely stopped lanes are not comparable speed rankings.

## Cancellation and storage

In separate single-session probes the local provider withheld visible output until the replacement turn finished. Each probe required both a matching `CANCELLED` event and a successful new turn on the same controller. No provider-side cancellation or remote resource cleanup is inferred.

| Store | Cancelled / replacement completed / planned pairs | Cancel request to terminal p50 / p95 (ms) |
| --- | ---: | ---: |
| memory | 1 / 1 / 3 | 10.1 / 10.1 |
| jsonl | 3 / 3 / 3 | 10.3 / 11.7 |
| sqlite | 3 / 3 / 3 | 16.7 / 17.4 |

Each group ran a new loopback service and fresh store. CLI process configuration sets two Tokio worker threads. Memory, JSONL and SQLite are real backends. The only provider is the existing deterministic local SSE responder; no user tools, live inference, external telemetry, replay-cache timing, or billing is measured. Stock CLI, no OpenTelemetry sink or exporter. Host CPU and process RSS/high-water snapshots are in the receipt, not attributed to individual turns.

## Repeat

From the repository root, build a clean binary separately and keep that exact executable. Python 3.11+ on Linux; only standard library scripts and the existing replay/service fixture are used.

```sh
python3 -B benchmarks/concurrent-turns/pilot.py \
  --binary /path/to/pinned/norte --out /tmp/norte-new-concurrency-run \
  --widths 1 4 8 16 --backends memory jsonl sqlite --rounds 4 --cancel-pairs 3
```

Use a new output path. Nonzero status means at least one correctness condition failed. See [raw turn records](pilot-20261209/samples.jsonl), [aggregate and process snapshots](pilot-20261209/summary.json) and [input fingerprints](pilot-20261209/metadata.json). The client measures from command submission until observation: acknowledgement, first visible nonempty text (read after the ack; may already be buffered) and correlated terminal state. Expected and actual provider-call counts distinguish lost/rejected/prevented work from completed inference.

Not measured: long-duration fairness, queue saturation behind one session, wide cancellation storms, memory leaks or peak allocation profiling, 1M-token contexts, browser clients, per-provider or per-model performance. Use a frozen clean revision and identical captured fixtures before reporting a before/after comparison.
