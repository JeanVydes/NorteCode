# Live storage benchmark

## Historical result: Savant 1.4, 2026-12-09

**14/14 actual model turns passed, plus 3/3 restart checks.** This is one short integration check per workload/backend, not a model-quality leaderboard, a storage speed ranking, or a load test. The seed specifies the fixture contents, not model sampling. The Norte CLI and RAEP server ran in private temporary directories; a workspace-confined `read` was the only enabled tool. No repository contents, credentials or user messages were used as prompts. The CLI referenced the existing key source, not a credential pasted into a command.

| Backend | Exact marker (ms) | Read fixture (ms) | Two concurrent turns (each, ms) | Restart / recall without repeating the marker |
|---|---:|---:|---|---|
| memory | 1,980 | 5,438 | 1,015 / 1,197 | Earlier session absent, as designed |
| jsonl | 1,123 | 7,268 | 1,032 / 1,120 | Present; recalled in 1,285 ms |
| sqlite | 1,004 | 9,866 | 1,242 / 1,225 | Present; recalled in 1,265 ms |

Times are client wall time, not time to first token. The exact file value was absent from the prompt. Model identity is the pinned **requested** provider/model `subq/subq-savant-1.4`, not an attested internal SubQ model revision. The provider request count, token usage, billing, and live-service RSS were not recorded; 14 is **turns**, not HTTP requests. Do not infer zero cost or attribute latency differences to persistence. This does not test host power loss, multi-machine scaling, or sustained concurrency.

## Reproduce with an explicit route

The generic runner does not choose a provider/model, load personal credentials, or use a key store. Supply canonical catalogue files, a matching pair of IDs and the name of one credential environment variable declared by that provider. Set that variable outside the command (e.g. using your CI secret store); only the daemon receives it. Python 3.11+:

```sh
python3 -B benchmarks/live-storage/run.py --binary /path/to/norte --out /tmp/new-live-run \
  --providers-file /path/to/providers.json --models-file /path/to/models.json \
  --provider "$PROVIDER_ID" --model "$MODEL_ID" --credential-env "$CREDENTIAL_ENV_NAME"
python3 -B benchmarks/live-storage/failures.py --binary /path/to/norte --out /tmp/new-replay
```

Only the first command makes live calls. Choose a fresh output directory. Current limits: 14 turns, concurrency two, two model/tool iterations, no retries. The historical run used one retry; later metrics do not apply retroactively.

Norte CLI `0.1.0`, binary SHA-256 `62a9aef72d1de2f08a55ccde9fc77f75133b53dffc55dac852f01993005e8136`; the working tree was under concurrent development. The binary's hash, not an assumption that HEAD fully describes it, identifies the tested artifact. Machine/seed/checkout metadata and individual outcomes: [live metadata](live-01/metadata.json), [live samples](live-01/outcomes.jsonl).

## Separate local failure run: 15/15

Five independent checks on each of memory, JSONL, and SQLite. A synthetic HTTP server on loopback, not SubQ, emitted 503, disconnected after reading the request, or withheld response headers. The CLI returned a failure for both transient cases after exactly two observed requests (initial + one configured retry); the two-second idle deadline surfaced a timeout with one observed request. Cancellation before headers and after an open stream each produced a terminal cancellation for the targeted turn, 15.9–68.4 ms after acknowledgement/request measurement began. This is not a provider-side cancellation guarantee. Service RSS after these fixtures ranged 59,472–68,628 KiB; process snapshots are not per-turn allocations. [Samples including stderr and resource snapshots](replay-02/outcomes.jsonl).

[The initial fixture run](replay-01/outcomes.jsonl) is retained for transparency. Its six false negatives came from expecting one network request on a transient failure with one **retry** configured. Correcting that test oracle, not the runtime, produced the 15/15 run. Results from the two fixture runs are not pooled.
