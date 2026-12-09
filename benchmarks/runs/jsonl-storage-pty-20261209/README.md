# Local JSONL backend smoke, 2026-12-09

15/15 workload attempts passed on the actual architecture CLI/service binary. Five groups each created and verified three simultaneous sessions (15 sessions total). Five separate graceful restart checks recovered their persisted session; five launches produced a recognizable real PTY frame. No case in this slice invokes a provider.

| Workload | Pass | Median | Observed p95 (n=5) |
| --- | ---: | ---: | ---: |
| Three concurrent session creations + list oracle | 5/5 | 162.459 ms | 736.961 ms |
| Graceful service restart + durable-session oracle | 5/5 | 193.289 ms | 258.049 ms |
| PTY process startup to recognizable first frame | 5/5 | 133.184 ms | 307.558 ms |

The machine was concurrently compiling Rust projects. Results establish correct execution, not an isolated performance baseline. With five samples, nearest-rank p95 is the observed maximum. See metadata for executable digest and samples for startup cost, actual RSS and CPU observations.
