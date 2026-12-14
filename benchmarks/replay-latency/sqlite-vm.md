# SQLite replay journal: bounded work and migration costs

Run on Linux with a locally built CLI (no tokens or external provider):

```sh
python3 -B benchmarks/replay-latency/sqlite_steps.py --binary target/debug/norte
```

The runner opens a temporary real service, makes one loopback model turn, stops it, uses a corresponding persisted token frame as a template and loads interleaved fixture frames through the backend's **exact INSERT**. It executes the SQL files compiled into the Rust backend. It reports SQLite version, hashes, schema, query plans and VM progress counted every instruction, including triggers. The VM used for counts is Python's SQLite, not necessarily the binary's bundled version. These are statement work counts, not disk reads, service latency, Rust deserialization, WAL/commit time, or a proof of constant B-tree IO.

Use `--apply-checkout-schema` **only for an explicitly labeled upgrade experiment**: it runs the checkout's exact replay DDL on the private database previously created by the supplied binary. The default does not alter the schema; use that mode to validate installation in a candidate binary.

## Measured upgrade witness

CLI SHA-256 `b9d690758d3948a7fa9ecaabde6c78ad6e726d007e6f3936360a4198b2ba8e9a`, Python SQLite 3.46.1, same source-generated query inputs, before vs after the partial index on session where seq is non-null. JSONL receipts: [unmodified service schema](sqlite-vm-before.jsonl) and [checkout DDL applied](sqlite-vm-after.jsonl).

| Work counted | Result |
| --- | --- |
| Two-row read after 64 / 512 / 4096 initial unsequenced records | Before: 427 / 2,667 / 20,587. After: 105 / 105 / 105. The indexed arrival boundary is not the minimum sequence: an arrival sequence of 5 then 2 returns boundary 5 and window [2,5]. |
| Pages returning 1 / 8 / 32 actual frames | 80 / 255 / 855 instructions after the change at all three retained depths; the query plan still sorts the **bounded page**, not the history. |
| Ordinary append after usage row exists | 85 instructions vs 77 without the additional index. The change favors bounded reads at a measurable write cost. |
| No eviction vs each actually evicted frame | 26–29 vs 107 instructions after upgrade. The production eviction loop additionally checks once that no more trimming is necessary. Multi-row eviction is **not** constant per append. |
| First write to a legacy session with no byte-accounting row | About 788 / 5,268 / 41,108 instructions at increasing depths: the trigger must sum prior serialized frame bytes once. The following append takes 85. Creating the new partial index on an existing database also requires a one-time index build, not measured here. |

The test checks work across increasing retained histories with both a single active session and interleaved independent sessions. It checks actual seqs, first retained arrival, untouched peer rows, eviction count, and accounting bytes against stored bytes. For write plans, SQLite reports no `EXPLAIN QUERY PLAN` rows for a plain VALUES INSERT; trigger work is nevertheless included by the progress handler. VM count tolerances are relative within the same execution, not cross-version instruction budgets. These measurements do not assert the cost of other journal queries (e.g. administrative totals) or the cost of write contention.
