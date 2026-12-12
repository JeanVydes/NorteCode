# Slow SSE observers: two different checks

**Cross-session delivery:** `cargo test -p norte-code-raep --lib slow_sse_observer` uses the production HTTP router. Holding both HTTP response bodies unpolled (not merely pausing a TCP reader) makes the condition deterministic. One session publishes 48 durable acknowledgements into a 16-slot live ring. Its own observer must learn that delivery fell behind, with a positive loss count and no durable sequence on the diagnostic. The other session must still see its marker. Reattaching using the prior Last-Event-ID must return the original 48 frame IDs and sequence numbers in order, provided the journal retained them, as this fixture does.

**Actual socket pressure:** from the checkout, run:

```sh
python3 -B benchmarks/replay-latency/slow_observer.py --binary target/debug/norte --backend memory
```

The foreground and background are ordinary controller turns on separate sessions. A third TCP connection attaches as an observer of the busy session, uses a small receive buffer and stops reading until the busy controller has verified its terminal and exact output. The loopback provider emits 768 synthetic 8 KiB chunks while another session receives a short reply. The run fails if the busy turn finishes before the foreground, any controller loses a frame, or the paused observer does not actually receive a positive lag diagnostic. Only counts, monotonic elapsed times, sequence numbers, binary identity and hashes used for comparisons are needed; no prompts, completions, credentials, production traffic or provider timings are recorded.

This is a bounded correctness and pressure probe, not a throughput SLA. A passing socket sample alone does not distinguish a global broadcast ring from a session-specific ring; the unpolled HTTP-body test does. The SSE delivery queue belongs to connected observers, not to stored sessions. A journal append precedes durable live emission, and a connection to the same session shares its bounded ring with independent reader positions. This SSE test does not exercise WebSocket delivery. The public host-wide subscription remains available for embedders.

[One recorded memory-backend sample](slow-observer-sample.json) contains the exact candidate binary SHA and measured timings. It is not a comparison between stores, releases or providers.

## WebSocket attachment and delivery

`cargo test -p norte-code-raep --lib websocket_routes` exercises real authenticated loopback WebSocket upgrades. These checks cover idle delivery, two sockets using the same client label, exact-lease detach, capacity rejection before allocation, replacing a lease at capacity and disconnect cleanup. No model or provider is needed.

A connection can hold 16 sessions. The host supplies the actual session receiver during attach, before replay, and only a successful attach gives it to the connection. No receiver is selected by an incoming command's session label. A connection polls its authorized receivers in rotation; idle sockets have no global subscription, and a lag diagnostic belongs only to its own session and does not advance a cursor. A congested socket still shares its physical write capacity across its own sessions.

The upper bound is `max_connections × 16` WebSocket memberships, with a shared bounded live ring for each observed session. These are limits on subscriptions and frames, not a process-wide byte budget. No provider or workload speedup follows from these capacity bounds.

An independent authenticated TCP client checked idle delivery and exact detach
with three connections and three sessions on Linux CLI
`f2ac4a4a9c9511ea04d6cfd634aed8cc0dd1a61d77e1184f428c17bd2be3722a`.
A second socket witness filled 16 routes and confirmed that the seventeenth
was rejected and a same-session replacement still worked at capacity. All
requests stayed local; no provider call was made.
