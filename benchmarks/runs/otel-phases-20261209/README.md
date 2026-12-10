# Streaming phases through the SDK transport

**27/27 passed** on Linux at implementation commit `c923afd33ce47106790a5bdd19ead67321689d92`. Each of the memory, JSONL and SQLite backends ran three repetitions of three distinct cases: a completed stream, a stream cancelled after a reasoning delta but before visible text, and a completed prompt delivered through the actual headless CLI. Each sample used an isolated profile and store, the production host, and a scripted provider on loopback. No live inference call or external telemetry exporter was used.

For the nine completed streaming clients, the median time to the first SDK body bytes was **2.0 ms** from transport send. From the host's model call, the median first decoded output was **52 ms** and the median first visible text was **97 ms**. From RAEP input, the client first observed these events at **139.2 ms** and **184.7 ms** respectively. These are separate clocks with different starting points; the fixture deliberately delays output. They are not provider latency, a backend comparison or a production performance target.

All nine cancellation cases saw a decoded delta, no visible text, and a cancelled terminal state. Each had one network POST, one measured ledger row and a separate reconstructed history row, not a second call. All nine CLI calls returned the exact fixture reply. The report records only event labels, numbers and terminal outcomes, not prompt text, generated content or credentials.

* [Raw samples](samples.jsonl), [build and run fingerprints](metadata.json), [summary](summary.json).
* [Reproduction and clock definitions](../../README.md#sdk-transport-model-and-client-stream-timing).
* [Separate live Savant workload](../../savant-storage/README.md).
