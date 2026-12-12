# Slow SSE observers: two different checks

**Cross-session delivery:** `cargo test -p norte-code-raep --lib slow_sse_observer` uses the production HTTP router. Holding both HTTP response bodies unpolled (not merely pausing a TCP reader) makes the condition deterministic. One session publishes 48 durable acknowledgements into a 16-slot live ring. Its own observer must learn that delivery fell behind, with a positive loss count and no durable sequence on the diagnostic. The other session must still see its marker. Reattaching using the prior Last-Event-ID must return the original 48 frame IDs and sequence numbers in order, provided the journal retained them, as this fixture does.

**Actual socket pressure:** from the checkout, run:

```sh
python3 -B benchmarks/replay-latency/slow_observer.py --binary target/debug/norte --backend memory
```

The foreground and background are ordinary controller turns on separate sessions. A third TCP connection attaches as an observer of the busy session, uses a small receive buffer and stops reading until the busy controller has verified its terminal and exact output. The loopback provider emits 768 synthetic 8 KiB chunks while another session receives a short reply. The run fails if the busy turn finishes before the foreground, any controller loses a frame, or the paused observer does not actually receive a positive lag diagnostic. Only counts, monotonic elapsed times, sequence numbers, binary identity and hashes used for comparisons are needed; no prompts, completions, credentials, production traffic or provider timings are recorded.

This is a bounded correctness and pressure probe, not a throughput SLA. A passing socket sample alone does not distinguish a global broadcast ring from a session-specific ring; the unpolled HTTP-body test does. The SSE delivery queue belongs to connected observers, not to stored sessions. A journal append precedes durable live emission, and a connection to the same session shares its bounded ring with independent reader positions. Global host observers and WebSockets remain on the compatibility path; the test does not establish their isolation.

[One recorded memory-backend sample](slow-observer-sample.json) contains the exact candidate binary SHA and measured timings. It is not a comparison between stores, releases or providers.
