# Savant 1.4: storage smoke benchmark, 2026-12-09

**14/14 actual model turns passed, plus 3/3 restart checks.** This is one short integration check per workload/backend, not a model-quality leaderboard, a storage speed ranking, or a load test. The seed specifies the fixture contents, not model sampling. The Norte CLI and RAEP server ran in private temporary directories; a workspace-confined `read` was the only enabled tool. No repository contents, credentials or user messages were used as prompts. The CLI referenced the existing key source, not a credential pasted into a command.

| Backend | Exact marker (ms) | Read fixture (ms) | Two concurrent turns (each, ms) | Restart / recall without repeating the marker |
|---|---:|---:|---|---|
| memory | 1,980 | 5,438 | 1,015 / 1,197 | Earlier session absent, as designed |
| jsonl | 1,123 | 7,268 | 1,032 / 1,120 | Present; recalled in 1,285 ms |
| sqlite | 1,004 | 9,866 | 1,242 / 1,225 | Present; recalled in 1,265 ms |

Times are client wall time, not time to first token. The exact file value was absent from the prompt. Model identity is the pinned **requested** provider/model `subq/subq-savant-1.4`, not an attested internal SubQ model revision. The provider request count, token usage, billing, and live-service RSS were not recorded; 14 is **turns**, not HTTP requests. Do not infer zero cost or attribute latency differences to persistence. This does not test host power loss, multi-machine scaling, or sustained concurrency.

## Reproduction

Run from this checkout with the built Norte CLI, a fresh output directory, and Python 3.11+. Launch commands used:

```sh
python3 -B benchmarks/savant-storage/run.py --binary ~/Projects/NorteCode/target/debug/norte --out benchmarks/savant-storage/live-01
python3 -B benchmarks/savant-storage/failures.py --binary ~/Projects/NorteCode/target/debug/norte --out benchmarks/savant-storage/replay-02
```

Only the first command contacts SubQ. It targets the official HTTPS endpoint, uses the existing SUBQ_API_KEY or native CLI key store, enables only workspace-confined read, caps the plan at 14 turns and concurrency at two, and stops on an unsuccessful turn. One simultaneous sibling may already be in flight. Each service starts with isolated HOME/XDG paths and synthetic files. The recorded live run used the CLI setting `retry.max_attempts=1` (one additional retry on a transient failure) with two model/tool-loop iterations. Subsequent live runs disable retries entirely to stop immediately on a rate limit, pin the binary before launching clients, and capture service resource snapshots. Those later safeguards do not retroactively supply metrics for the recorded live run. No raw model transcripts or keys are logged. With existing output directories, pass new names.

Norte CLI `0.1.0`, binary SHA-256 `62a9aef72d1de2f08a55ccde9fc77f75133b53dffc55dac852f01993005e8136`; the working tree was under concurrent development. The binary's hash, not an assumption that HEAD fully describes it, identifies the tested artifact. Machine/seed/checkout metadata and individual outcomes: [live metadata](live-01/metadata.json), [live samples](live-01/outcomes.jsonl).

## Separate local failure run: 15/15

Five independent checks on each of memory, JSONL, and SQLite. A synthetic HTTP server on loopback, not SubQ, emitted 503, disconnected after reading the request, or withheld response headers. The CLI returned a failure for both transient cases after exactly two observed requests (initial + one configured retry); the two-second idle deadline surfaced a timeout with one observed request. Cancellation before headers and after an open stream each produced a terminal cancellation for the targeted turn, 15.9–68.4 ms after acknowledgement/request measurement began. This is not a provider-side cancellation guarantee. Service RSS after these fixtures ranged 59,472–68,628 KiB; process snapshots are not per-turn allocations. [Samples including stderr and resource snapshots](replay-02/outcomes.jsonl).

[The initial fixture run](replay-01/outcomes.jsonl) is retained for transparency. Its six false negatives came from expecting one network request on a transient failure with one **retry** configured. Correcting that test oracle, not the runtime, produced the 15/15 run. Results from the two fixture runs are not pooled.
