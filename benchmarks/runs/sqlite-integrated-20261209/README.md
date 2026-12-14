# SQLite real-process integration benchmark

**50/60 workload attempts passed.** The 10 failures are confined to cancellation: all 5 pre-header and all 5 post-header attempts were acknowledged, but returned the wrong terminal state. The [independent trace](../integrated-diagnostic-20261209/cancel-trace.json) matches the original turn ID and proves a subsequent turn was admitted three seconds later. This is incorrect reporting of a stopped turn, not a stuck session.

| Workload | Passed | p50 ms, passes | p95 ms, passes |
| --- | ---: | ---: | ---: |
| cancel_before_headers | 0/5 | — | — |
| cancel_turn | 0/5 | — | — |
| history_pages | 5/5 | 1280.13 | 1668.805 |
| parallel_turns | 5/5 | 810.976 | 927.615 |
| plain_turn | 5/5 | 490.636 | 575.917 |
| raep_turn | 5/5 | 255.568 | 298.582 |
| recovery | 5/5 | 902.829 | 2569.59 |
| repo_repair | 5/5 | 427.215 | 630.906 |
| session_fanout | 5/5 | 99.105 | 7127.038 |
| store_restart | 5/5 | 173.336 | 234.092 |
| tool_read | 5/5 | 533.282 | 620.262 |
| tui_first_frame | 5/5 | 131.277 | 191.112 |

The model is a loopback SSE responder. Actual file reading and writing, CLI/RAEP transport, turn coordination, sqlite persistence and TUI rendering ran locally. Median first text delta after the direct RAEP command acknowledgment was 108.720 ms. Tool repair required five fixture inputs to fail collectively before the edit and pass afterwards; it is **not** a model solve-rate claim. Counts of provider messages/bytes are observed; cache hits, token use and billed spend were not measured. No keys or remote providers.

Binary SHA-256: `8ff3adb1f922e917e61de457a945a7662fe360b2d2dade41180bfcc2923bba76`. The machine had concurrent builds and another short store run; five repetitions are too few for stable tails. The fanout p95 in particular is one slow sample, not steady-state capacity. No speedup comparison against a different revision is implied.

On the same executable, [JSONL](../jsonl-integrated-20261209/summary.json) passed all nine additional store recovery, history and code-repair attempts. Raw observations and run-specific source/binary provenance are adjacent to the summaries.
