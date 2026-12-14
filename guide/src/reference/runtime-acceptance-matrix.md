# Runtime composition acceptance matrix

This ledger distinguishes a supported production contract from evidence for one
specific workload. Source ownership and an implemented case do not by themselves
close its acceptance gate. Use the exact candidate revision, command, store,
client and executable digest when recording a receipt. Prior receipts in
[Extension runtime: evidence and open gates](extension-acceptance.md) and
[the fixture ledger](../../../benchmarks/extensions/README.md) are controls, not
certification of subsequent changes.


## Release candidate ledger · PR #39

**Release gate: blocked.** Local integration base:
`9668ed6bd784c65a7f855942ed7d1301379b7aaf` plus uncommitted changes.
The base SHA identifies ancestry, **not** the tree that produced the local
observations below. The existing draft is the only integration branch. The candidate is the
managed daemon and noninteractive CLI over RAEP 2. The previous TUI is not
a build or acceptance target; a replacement and Faceta are separate work.
No receipt here authorizes a merge, publication, tag, or an upstream pin change.

States apply to the named gate, not to the project as a whole:

- **Implemented:** source or a fixture exists; not exercised through its target entry point.
- **Integrated:** present in the single candidate tree; acceptance still incomplete.
- **Verified:** exercised on the exact candidate, with a reproducible receipt and the stated limits.
- **Blocked:** a named missing prerequisite or failed gate prevents acceptance.
- **Out of scope:** not required for this candidate and not counted as a pass.

| ID | Gate and owner | State | Evidence or condition to close |
| --- | --- | --- | --- |
| A1 | Managed RAEP 2 daemon, stores and carriers — host + persistence | Integrated | Workspace dependency graph has no RAEP 1 edge. Synthetic managed tests cover WebSocket and HTTP create, exact-owner lookup, submit, history, jobs, usage, reject unowned roots and repeat 33 sequential turns. SQLite adoption preserves history without adopting legacy receipts. Run real-process restart/recovery and fail-closed legacy data checks on the RC. |
| A2 | Remove RAEP 1 sources, adapters, launch paths and pilot-only fixtures — host + clients | Blocked | Retire the old UI and inactive transport modules separately from legitimate host operations; preserve domain authorization and persistence rules without a compatibility transport. No opt-in pilot is an RC witness. |
| A3 | Controller fencing and recovery — host + security | Blocked | [RAEP PR #3](https://github.com/JeanVydes/RAEP/pull/3) adds one-shot local admission at `7416b363da6e7f50264d3dee6cb5f8e86b0b512a`. It does not fence external effects. Wait for upstream acceptance before updating the existing RAEP pin `50506025`; then verify stale controller/ticket denial, expiry/revocation, host-owned reservation, restart and explicit indeterminate disposition. |
| B1 | Real CLI/headless, streaming, replay, history, sessions and takeover — CLI | Blocked | The assembled binary has not run the two-process fixture. The current RAEP pin can evict the origin after ACK, so a fresh client with no trusted position cannot reopen that session merely by ID. HTTP/SSE and WS verify the correlated gap before Submit and refusal to infer a cursor; the advertised high-water mark is not a receipt. Verify both recovery from an application-confirmed device checkpoint and authorized bootstrap for a new device with no checkpoint. Then exercise real daemon and CLI processes, backpressure and live takeover. |
| B2 | Tools, jobs, approval/private actions and plugin results — CLI | Blocked | Session-owned reads and a presentation projection are integrated. Verify job operations, denied observer writes, controller lease on private actions, and readable historical fallback. No fake success or secret-bearing durable event. |
| C | Minimal/official/custom distributions and external ABI — plugin API + distribution | Blocked | See [extension ledger](extension-acceptance.md#release-candidate-extension-ledger). All three profiles must exercise the same runtime and authorized public contracts. |
| D | Context, prompts, memory and continuity — context owner | Integrated | Revision-bound projection, prompt composition and host ownership enforced in source. Re-exercise eligible selection, immutable canonical history, provenance and recall, staleness, cancellation, budget and continuation across restart. Legacy fallback/strategy ownership requires separate evidence. |
| E | Admission, cancellation, fairness, messaging, budget, recovery and shutdown — runtime owner | Integrated | Lifecycle and store tests exist. Verify real contention/fairness under multiple parents, independent strategies, ephemeral agent expiry, completion versus cancel races, shutdown, and unresolved external effects. `ReadyWork` is not yet consumed by the host; quotas and per-queue FIFO are not a fairness receipt. Standalone ephemeral-agent tests do not verify admission over managed RAEP 2. |
| F | Authorization, resource limits and confinement — security reviewer | Blocked | Require deny/revoke/expiry at the final protected boundary, per-owner resource access, private presentation, bounded processes, shell/filesystem/network policy and credential redaction. Trusted native loading is not OS isolation. Explicit non-loopback bind does not add TLS; Host/Origin validation does not protect bearer credentials over a plain network. Verify transport policy before wider deployment. Managed recovery now preserves and excludes sessions with foreign or missing workspace bindings before repair. This is not filesystem isolation or a migration/adoption policy for historical rows. |
| G | Candidate workloads, failure tests, benchmarks and dogfooding — acceptance | Blocked | Reuse the fixture suites below only after building the actual candidate. Record backend, platform, executable digest, workload seed/concurrency, recovery outcome and cleanup. Report provider latency/usage separately from observed harness overhead; leave unobserved phases unknown. |
| H1 | Isolated SDK registry migration — distribution | Implemented | All five direct SDK dependencies have a non-yanked crates.io `0.1.0`. Isolated registry resolution succeeded for the workspace and both native fixture manifests. Compile and exercise the candidate, including feature profiles and the WASM graph. The main PR checkout still uses the SDK Git revision `b2f1e251`. |
| H2 | Clean install, profiles, platforms, packaging and provenance — distribution | Blocked | Verify install in isolated HOME/XDG without existing binaries/plugins, native plug-in digest and ABI, planned platform/MSRV matrix, and dependency/attribution checks. No automatic co-authorship. Do not release, merge or publish. |
| R | Independent architecture, security, regressions, dependencies, Git attribution and functional review — independent reviewers | Blocked | Review the single frozen commit and its evidence, then run the full gate set. A sub-suite pass and green prior CI do not close this row. |
| O | Previous TUI, its replacement, Faceta, ICR, marketplace, WASM plug-ins and future strategies | Out of scope | Neither prerequisites nor counted as accepted. The WASM **client** build remains a distribution gate. |

### Receipt format

Record each closed gate with the complete candidate SHA, exact executable and
fixture digests when used, command from the repository root, platform/toolchain,
backend (or N/A), exit status and measured result, and limitations. Link its CI
job or include a reproducible test name. For a local experimental tree, identify
the base SHA and delta separately and leave the gate open. Whether a receipt is
historical or scoped is part of the result.

Current local observations (Linux x86_64, Rust 1.99.1; not RC receipts):

- Headless cut: `CARGO_INCREMENTAL=0 cargo +1.99.1 test --offline --locked -j1 -p norte-code-cli --test managed_plugins -- --test-threads=1` passed three real-daemon cases on temporary SQLite and a scripted provider. These cover four tool cases under three profiles, two separate CLI processes with one committed session and confirmed local state, and canonical history/metadata. The fresh-profile negative control rejects an unavailable replay prefix before another inference.
- The exact ignored bookmark test in the extension ledger passed separately with the newly rebuilt external library. Discovery, generic CLI Invoke, and failure without the explicit ReadState grant are verified on that fixture. This does not prove live revocation or writable extensions.
- The CLI's persisted cursor applies only to fully settled output on the same Unix device. Pending submission state fails closed; no claim of automatic crash reconciliation, another device's bootstrap, or non-Unix headless operation. The RAEP pin is unchanged.


- `python3 -B tools/architecture_check.py --raep2-only` passed on the integration tree.
- `CARGO_INCREMENTAL=0 cargo +1.99.1 test --offline --locked -j1 -p norte-code-client --features native --lib`: 37 passed using scripted responses on Linux x86_64 in the same integration tree, including cancellation for the accepted execution and no cancel after loss of the binding. Not a binary client or effect settlement test.
- `cargo +1.99.1 test --offline --locked -p norte-code-agent --lib request_projection`: 6 passed with in-memory inputs, including rejection of a whole projection containing an ineligible mixed row. Not a persistence or provider continuity test.
- `cargo +1.99.1 test --offline --locked -p norte-code-raep --lib raep_interop::managed:: -- --nocapture`: 4 passed, managed router with SQLite and loopback HTTP/SSE and WebSocket, using a scripted model. Includes reattachment and window reuse after 33 sequential turns, not daemon-process survival or saturation.
- `CARGO_INCREMENTAL=0 cargo +1.99.1 test --offline --locked -j1 -p norte-code-raep --lib -- raep_interop::managed:: raep_interop::restart:: raep_interop::reconnect:: --test-threads=1`: 10 passed, 0 failed; 2 child entry points ignored by the parent harness and exercised by parent tests. Linux x86_64, SQLite and synthetic loopback, base `9668ed6b` plus local delta (tracked diff SHA-256 `c13c3e70c74bf916de9afbd0fa07aa8db2dae881488ee4be708e6988a944060f`). Includes actual child process loss, refusal after a prepared submission, HTTP resume without resubmitting, and an independent HTTP turn settling while a WebSocket client is not reading. The latter is not a saturated socket, fairness or soak test. Not fresh-machine reconstruction after ACK eviction and not a production launcher test.
- `cargo +1.99.1 test --offline --locked -p norte-code-raep --lib raep_interop::managed::workspace_scope::managed_workspace_quarantine_precedes_repair -- --exact --nocapture`: the synthetic regression fails before and passes after the managed workspace guard. With an isolated Linux child, SQLite and one principal, an eligible interrupted session is repaired; foreign and unbound rows are unchanged and not discoverable or attachable. Stored paths are not opened; identity of moved directories, related sessions across workspaces and historical adoption are not certified.
- `cargo +1.99.1 test --offline --locked -p norte-code-store-sqlite --features session-journal --lib -- journal:: creation:: --test-threads=1`: 45 passed, one ignored subprocess entry point. The parent tests for process loss after reservation and commit passed.
- `cargo +1.99.1 test --offline --locked -p norte-code-store-sqlite --test history_scale -- --nocapture`: 1 passed, ordering for an in-memory SQLite history of 2,048 nodes, not a disk or end-to-end overhead benchmark.
- `cargo +1.99.1 clippy --offline --locked -p norte-code-client -p norte-code-raep -p norte-code-store-sqlite --lib --tests -- -D warnings`: passed; does not include CLI or TUI.
- The previous workspace build failed in the retired TUI. That failure is historical, not a release gate. Require a fresh build of the headless workspace; never use a stale binary as acceptance evidence.

### Candidate workload checklist

Use synthetic loopback peers and fresh temporary stores; preserve raw output
and fail on skipped or zero matching tests. These recipes are not passes:

```sh
cargo test --locked --offline -p norte-code-store-sqlite --features session-journal --lib -- journal:: creation:: --test-threads=1
cargo test --locked --offline -p norte-code-store-sqlite --test history_scale -- --nocapture
cargo test --locked --offline -p norte-code-raep --lib -- raep_interop::managed:: raep_interop::restart:: raep_interop::reconnect:: --test-threads=1
cargo test --locked --offline -p norte-code-cli --test managed_plugins -- --test-threads=1
```

The managed repeated-turn check covers capacity reuse and replay retention,
not 33 concurrent turns or a soak. Capacity, slow readers across sessions,
and sustained Linux process limits require separately measured runs. The
historical `tools/benchmark-harness/runtime.py` still dispatches RAEP 1
client traffic. Port the driver to the shared RAEP 2 client and keep the
fixtures, workload parameters and measured reports; do not add a shim.
Provider mock paths such as `/v1/responses` are not RAEP routes. Do not run
live-provider benchmarks or infer uninstrumented causal phases.

### Attachment recovery after retention

Treat same-device resume and fresh-device bootstrap as distinct gates:

- For same-device resume, persist the applied projection and its confirmed
  position together, scoped to the authenticated deployment, owner, workspace,
  session and stream. Reopen without submitting another turn. A cursor alone
  does not migrate client state or certify that a result was rendered.
- For a fresh client after eviction, an authorized, bounded projection must
  establish exactly what stream prefix it covers before the client supplies an
  `after` position. Discovery, a replay-gap diagnostic, and the journal's
  high-water mark establish no such coverage. The current history operation
  requires an attachment, so it cannot supply this bootstrap.
- Test a state change or further retention between projection and attachment:
  either recover an exact projection and suffix with no missing or duplicate
  canonical IDs, or fail explicitly before Submit. Repeat over WebSocket and
  HTTP/SSE with both a fresh CLI and a fresh terminal UI. Reject foreign
  owners and workspaces without exposing state or accepting effects.
- A projected prefix does not carry controller authority, private approval
  material, or proof about indeterminate external effects. Restore those only
  through their separately authorized paths; never retry an ambiguous submit
  as a consequence of attaching.

### Isolated SDK checkpoint

In a temporary copy of the integration tree, change the five root SDK
dependencies and the feature-limited `norte-code-wire` SDK dependency to
`=0.1.0`, keeping the RAEP and terminal graph unchanged. In that copy, resolve
`Cargo.toml`, `benchmarks/extensions/bookmark-fixture/Cargo.toml` and
`extensions/context-compaction/native/Cargo.toml` with Cargo metadata.
On Linux x86_64 with Rust 1.99.1, all three resolved to the registry and
`cargo +1.99.1 check --offline --locked -p norte-code-agent -p norte-code-raep --all-targets`
passed in the isolated copy. `cargo +1.99.1 check --offline --locked --all-targets
--manifest-path <fixture-manifest>` also passed for both native fixture manifests.
These are compile controls: native loading, installation, the combined workspace
and the platform/feature checks remain open. Keep this checkpoint separate until the compatibility review.
With Rust 1.100.1, the isolated client's `--no-default-features` cross-checks
passed for both `wasm32-unknown-unknown` and `x86_64-pc-windows-gnu`.
Windows default-feature `--all-targets` stopped in the `ring` build script
because `x86_64-w64-mingw32-gcc` was absent. Neither cross-check runs a
native Windows executable; the Windows binary and installation gates stay open.

## Existing gate inventory and historical receipts


| Gate | Owner and production entry points | Demonstrated behavior and remaining acceptance |
| --- | --- | --- |
| Runtime invariants (5) | Agent lifecycle and admission; service publication through RAEP; CLI/TUI | Interactive, detached, child-triggered, queued and replayed turns have a shared publication path and opaque identity. Verify shutdown/restart, admission and release across competing parents and model/tool failures on the candidate; one producer's terminal does not prove every consumer received it. |
| Extension contracts, lifecycle and equivalence (6–8) | Plugin API and host; CLI packages the distribution | Scoped typed tools, private CAS state, actions, observations, strategy selection and revocation exist. Independently compiled bookmark fixture exercises public contracts across memory, JSONL and SQLite. Same-owner plugin-owned CAS migration on reinstall preserves history, rejects a denied write and leaves an unknown schema intact on SQLite and JSONL. Hot replacement, arbitrary schema migration and in-flight effects remain distinct gates. |
| Context, compaction and continuity (9–12) | Agent owns revision/admission/materialization; context extensions supply policy; Norte encodes provider wires | Revision-bound masking, recall and measured-usage idle/eager behavior leave historical IDs and content alone. A bounded policy can nominate one extra eligible old input while retaining mandatory context. Full selection/pruning, semantic compaction and scheduling remain distinct gaps. Separate legacy summarization policy from activation, prove async staleness/cancellation, and verify bounded usage/cache/continuity. Scope remote provider state to its exact route and history, never a logical session. |
| Prompt, memory and skills (13–15) | Profile/skill authorization in agent; guides and effective context from extensions | Static policy contributions have provenance, order and explicit grants. Live skill gate can narrow permissions. A composed switch changes both prompt guidance and effective context without changing the protected prefix. Removing the restrictive plugin at restart restores only permissions already allowed by the host. General resource selection and scoped project or cross-session memory remain open. Do not promote untrusted inputs into protected instruction roles. |
| Supervision and scheduling (16–20) | Host supervisor/FIFO, child jobs and quotas; selectable orchestration via CLI | Stable work IDs, cancel, results, bounded messaging and detached continuation are supported. Message receipt does not establish exactly-once execution. A claimed orphan is reported indeterminate without relaunching; the detached bundled orchestration fixture verifies continuation after both clients disconnect. Neither proves a durable pending queue. Verify independent strategies, background fairness and workload budgets. |
| Inference and evaluation (21–22) | Agent validates routes, grants and accounting; existing Norte Layer/Continuation executes provider requests | Same-provider fallback, bounded output layer and metadata-based completion rejection are exercised. Verify cumulative accounting, approved route changes and meaningful semantic evaluation with one host-owned terminal; not raw secret or request access by default. |
| Tools, isolation and integration (23–25) | Agent owns final effects and confinement; plugin host owns contribution authority | Typed session tools and restrictive tool/skill gates are proven. Validate reauthorization after argument/scope changes and generic integrations. In-process capability checks are **not** an OS sandbox. Portable isolation, durable process lifecycle and the trusted native restart boundary need explicit verification. |
| Persistence and delivery (26–27) | Memory/JSONL/SQLite and agent session history; RAEP host and carriers | Core history and CAS/reopen have shared fixtures. The pressure fixture verifies another session can settle while a reader is blocked and checks exact replay on three stores. Finish sustained saturation and in-flight work, fork, rewind and cancellation across stores; one fixture does not bound fanout cost. |
| Client and configuration (28–29) | CLI/TUI client controls; config determines active profiles and grants | Detached transcript, takeover and private typed actions are verified. A generic document viewer is not retired application policy. Verify no TODO/Plan entry points on real request/CLI/TUI surfaces, removal fallback, and explicit minimal/official/custom selection without editing user files. |
| Performance, benchmarks and observability (30–34) | Benchmark harness, durable stores, host/carriers and opt-in SDK telemetry | Provider-agnostic fixture and cost phases exist. Require production SQL work count, JSONL rotation, saturation, per-session fanout, internal delivery phases, soak and cleanup. Keep provider latency/tokens separate from runtime usage/overhead and label unobserved intervals. |
| Dependencies and protocol convergence (35–36) | Norte Code separately pins SDK and RAEP | Historical dependency baselines do not describe the current cutover. See A3 and H1 above for the live dependency and remaining acceptance. |
| Distribution, engineering review and release (37–45) | CLI composition root, guide and draft integration branch | Verify the composition scenarios below and independent public fixture. Final gate includes strict feature profiles, MSRV, platform/WASM, advisory, CI, evidence review and representative recovery/capacity workloads. No intermediate push, number of plugins or historical green run constitutes release acceptance. |

## Composition scenarios

| Scenario | Acceptance witness | Remaining limitation |
| --- | --- | --- |
| Minimal | `benchmarks/extensions/minimal_distribution.py`: select `bundled: []`, no plugin grants, explicitly allow only `read`; observe the core tool call, output, and canonical history on the real CLI/daemon. | An empty bundle alone does not remove legacy tools from a permissive profile. Explicit tool selection makes this test minimal; it does not prove legacy policy extraction. |
| Official | CLI packages identifiable policies through the common API. The composed fixture runs the official context mask and static prompt guidance together; other witnesses exercise recall, delegated work and direct actions. | A single production-ready composition must exercise them together through public capabilities and not rely on privileged fallback policy. |
| Alternative | The same executable and restored SQLite session use an independent count strategy plus conditional prompt guidance, then return original content with both grants withheld. | Prove meaningful joint replacement of context, inference and orchestration, rather than selection of a different list of names. |
| External application | Build the native bookmark fixture independently; use its tool, scoped CAS, view and private action without importing runtime internals. | Same-owner reinstall and state migration are covered in SQLite and JSONL; CI rebuilds the fixture for the current ABI. This is not hot swap, arbitrary upgrade or process isolation. |
| Sustained operation | Continue sessions with disconnected clients, renew after restart, exercise contested work and slow readers with controlled peers. | Finish representative crash/cancellation/soak and resource recovery evidence. |

## Recent CI witnesses

These are one-workload receipts on the integration PR, not release certification:

| Integration commit | Reproducible witness | Claim boundary |
| --- | --- | --- |
| `1e13739e` | `context_strategy_swap.py --compose-guidance` and `autonomous.py --mode detached --orchestration --takeover` | Two context/prompt compositions and a controlled removal. An admitted child completes after detach, and explicit terminal takeover admits the next prompt. No pending-work restore, fairness or native hot swap. |
| `50a0d792` | `bookmark_upgrade.py` on SQLite and JSONL | Plugin-owned CAS schema transition on reinstall; old IDs, history and future schema bytes survive. No automatic host migration or interrupted-migration recovery claim. |
| `edae89c4` | `review_tools.py --skills` | Withdrawing a restrictive policy at restart restores only what the profile allows. A host deny still blocks reads, independent of the plugin. Not a live unload or an OS isolation test. |
