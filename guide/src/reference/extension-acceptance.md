# Extension runtime: evidence and open gates

This is an acceptance ledger, not a promise that a declaration is implemented. The stable local comparison is `c2ce1bbb`. Re-run the affected rows on the actual candidate: results from an older binary or an SDK checkout do not certify it. The [design decision](plugin-runtime-design.md) explains the ownership boundaries.


## Release candidate extension ledger

This section is the extension counterpart of the
[runtime release candidate ledger](runtime-acceptance-matrix.md#release-candidate-ledger--pr-39).
It applies to the PR #39 integration checkout, base
`9668ed6bd784c65a7f855942ed7d1301379b7aaf` **plus local delta**.
Nothing below is a verified RC receipt. Entries farther down this page
describe historical coverage and independent controls.

| ID | Gate and ownership | State | Evidence required to close on the exact RC |
| --- | --- | --- | --- |
| C1 | Minimal / official / custom distribution — CLI + plugin host | Blocked | Real daemon and CLI use one transport/runtime and selection mechanism. Minimal runs with explicit tool selection and no bundled policies; official runs the official policy set via public contracts; custom loads an independent set without privileged core dispatch. Compare canonical history and output on a synthetic peer, not selection names alone. |
| C2 | External ABI, loader and lifecycle — plugin host + distribution | Integrated | ABI 17 and mismatch rejection are integrated. The external bookmark library builds and a managed CLI test separately checks RunSessionTool and ReadState; the test awaits a working candidate binary. Rebuild/load with the candidate compiler/allocator/features, then verify owner-scoped CAS, reinstall, denial and recovery. Build and loader rejection alone do not prove operational equivalence or hot swap. |
| C3 | Private actions, result rendering and revocation — host + headless CLI | Blocked | Live plug-in administration is explicitly unavailable in the CLI; the managed host's domain reads do not supply action authority. Test authenticated actions through the real CLI, observer denial, stale controller and stale revision refusal, unknown-view fallback and historical display after removal. Do not widen public durable observations to carry private arguments or approval secrets. |
| D1 | Effective context vs canonical transcript — context/runtime | Integrated | Prove selection, pruning, recall/compaction and authorized activation against currently eligible scoped content; compare original IDs and bytes independently. Exercise stale/revoked/cancelled candidates, restart, prohibited scopes and budget. |
| D2 | Prompt provenance, composition, memory and continuity — context/runtime | Integrated | Verify explicit ordering, mandatory protected prefix, grant-based context and resource access, removal and continuity with inspected outgoing requests. Historical or external content stays data; no cross-session memory is implied. |
| E1 | Replaceable orchestration and supervisor — runtime + extensions | Integrated | Verify independently selected strategies, controlled ready work, fairness across competing parents, capacity return, cancellation, shutdown and recoverable versus indeterminate state. The host keeps hard limits and durable authority. |
| F1 | Extension authorization and native trust boundary — security | Blocked | Prove final-effect reauthorization, namespace/owner isolation, expiry and revocation using non-secret sentinel fixtures. Native plug-ins run as trusted code; no filesystem/process/network sandbox or portable ABI is inferred from capability checks. |
| G1 | Resource and overhead controls — acceptance | Blocked | Run paired no-policy/default/alternative workloads at controlled provider latency, with saturation, interruption, restart and timing boundaries. Keep end-to-end latency distinct from measured harness phases. |
| H1 | Packages and isolated setup — distribution | Blocked | Install from a clean profile using the selected SDK release and matching external/official ABI. Include dependencies, supported platforms, provenance and clean removal. |
| O1 | Marketplace, WASM plug-ins and future policy families | Out of scope | Not required to certify the RC; do not count as covered. Trusted native policies and the existing public contracts remain in scope. |

Close a row only with full candidate SHA, the exact command and result, backend,
platform/toolchain, limitations, and binary or fixture digests when applicable.
`Implemented` denotes code only; `Integrated` does not certify the workload.
Use `Verified`, `Blocked`, or `Out of scope` as defined in the runtime ledger.
No historic receipt below closes a row above.

### Scoped native loader receipt

Linux x86_64, Rust 1.99.1, integration base
`9668ed6bd784c65a7f855942ed7d1301379b7aaf` plus local delta:
`cargo +1.99.1 build --offline --locked --manifest-path benchmarks/extensions/bookmark-fixture/Cargo.toml --lib`
in a fresh target produced an ABI 17 bookmark fixture with SHA-256
`199c80b65de70a52b7d70d21acfb3c2ec5b5827433d8ec9cbb4b7056416c310f`.
An independent public-loader probe registered exactly `public-bookmark` and
its command, refused an ABI 16 control before factory lookup, and refused an
ABI 17 control without a factory. This is a loader receipt, not a daemon,
permission, profile, isolation, or installed-package receipt.

The managed candidate gate still requires the exact freshly rebuilt fixture:
`NC_BOOKMARK_FIXTURE=<library> NC_BOOKMARK_SHA256=<digest> cargo +1.99.1 test
--offline --locked -p norte-code-cli --test managed_plugins
bookmark::managed_external_bookmark_requires_separate_read_state_grant -- --exact --ignored`.
The previous TUI is out of scope. Run this with a fresh headless CLI and native fixture; an older executable cannot certify the candidate.

The headless checkpoint passed this exact test on Linux x86_64 with SQLite and
a scripted provider. The rebuilt external library digest was
`5eede620075881d3125118de0ff9e121759a78bded065da91ec62b8a4aa26ab5`.
The CLI discovered and invoked the read-only descriptor and refused the profile
without ReadState. The test is a grant comparison, not in-place revocation or
authorization to mutate extension state.



## Baseline that extensions must not break

| Requirement | Exercised path at the baseline | Bound on the claim |
|---|---|---|
| One turn owner regardless of origin | Both client collection and the autonomous drain call `publish_turn_event`; host tests `subagent_child_completion_starts_a_distinct_parent_turn_live_and_on_replay` and `autonomous_job_turn_keeps_its_real_id_across_reattach_steer_queue_and_cancel`. | Producers remain separate. A terminal follows the durable transition. This is not a guarantee that all consumers stay caught up. |
| Canonical identity to the screen | `benchmarks/replay-latency/autonomous.py`, live and detached with an explicitly requested takeover; `norte-code-cli/tests/headless_receipt.py`. A child can be active after the parent's terminal; autonomous text survives reattach. | Scope is SQLite, real daemon/sockets/terminal, loopback provider. The client never treats a numeric ordinal as an opaque ID. |
| Per-parent quotas and optional host ceiling | Agent tests `subagent_admission_is_per_logical_parent_with_an_optional_service_ceiling`, `subagent_spawn_and_cancel_return_capacity_even_when_job_registration_fails`, and restart/delivery failure cases. | Per-parent executions are separate from global jobs limits; an idle/restored child does not occupy a slot. |
| Replay append/read scaling | `norte-code-store-sqlite/tests/replay_scale.rs` and [store, observer and PTY methodology](../../../benchmarks/replay-latency/README.md), across memory, JSONL, SQLite. | SQLite's indexed cursor and transactional byte accounting are not an end-to-end latency measurement. JSONL still scans for integrity; the depth-512 workload does **not** demonstrate sustained rotation cost. |
| Slow observers, cross-session broadcast, ordering and head-of-line blocking | The per-session emission queue, bounded runtime ingress and journal-loss recovery have functional tests. | Mixed-rate publishers with a lagging peer need a separate workload; do not infer fanout cost from a single healthy client. |
| Host-to-client delivery | The terminal benchmark records the fixture's provider write, a real peer's matching data and a tmux screen observation with one monotonic clock. | Those three instants do **not** identify when the host persisted a frame, enqueued a socket write or applied a TUI event. Keep unobserved stages unknown. |
| Transcript across compaction | `multigraph_public_item_pages_preserve_every_accepted_delivery_after_sqlite_reopen` checks all 17 original items; `sealed_transcript_*` and `sealed_history_frontier_is_visible_without_stopping_the_active_turn` exercise real stores and consumer behavior. | No legacy migration. If original identity cannot be proved, expose the frontier, not fabricated items or a terminal error. |
| Config startup and compatibility | `norte-code-cli/tests/config_startup.rs` runs the actual CLI with isolated HOME/XDG; valid legacy input, concurrent invalid configuration, redaction and non-mutating validation. | Rewriting user files is not necessary for compatibility; test plugin-specific format changes separately. |
| SDK / RAEP compatibility | Baseline predates the current SDK and protocol. | Verify Norte `b2f1e251` and RAEP 2 `50506025` in the candidate graph; do not carry old transport receipts forward. |
| Release gates | Workspace default / no-defaults: 1,462 pass, 0 fail, 5 ignored **per profile**; strict Clippy both profiles, docs, WASM client, configuration recipes and three-store loopback OTel. | Baseline is local only. Hosted CI, native Windows/macOS, minimum toolchain, advisory/deny/machete and coverage were not run on this commit. |

## Implementation acceptance

One application-independent operation contract must serve third parties and all bundled policies. A fixture that calls into private host internals is not evidence of this.

| Gate | Proof required before calling it complete |
|---|---|
| 1. Authorized public operations | Build an independent bookmark against the public API and load it. A real authenticated invocation reads bounded public history, observes a durable settlement or explicit gap, and uses namespaced state with CAS. Check empty vs denied, conflicting revisions, cross-session/plugin denial, revoked generation, backend failure, restart and quota. |
| 2. Composition and interface | Reject incompatible manifests/conflicts before swapping; withdraw contributions on disable. Prove stable order and revocation of in-flight authority, generic views/actions over CLI and PTY, observer denied effects, and readable fallback with an unknown view. |
| 3. Applications | Compile context-compaction and session orchestration independently. Verify them with a third-party bookmark fixture and remove each separately, with no application-specific dispatch in the runtime/RAEP/TUI. Verify generic historical presentation after removal, fork, rewind and restart. |
| 4. Harness and SDK mechanisms | Reuse the pinned SDK's actual layer/continuation, arbitrate scoped contributions and meter each downstream call. Harness hooks transform only their public operations. Test a distinct router, scoped resources, context-only hints, supervised jobs and idempotency. For effective context compare distinct authorized projections; test atomic activation vs stale/revoked candidates, protected content and immutable historical retrieval. |
| 5. Measurements and compatibility | Reproducible workload with no extensions vs defaults vs multiple observers/hooks and interactive actions; report provider and host phases separately, raw counts/failures/gaps. Verify additive legacy compatibility on real clients. No claim of native sandboxing, portable ABI or an isolated binding until implemented and exercised. |

Do not sum repeated profiles as unique tests or report a skipped workload as a pass.

## Choosing a different harness without forking the runtime

Application source lives in `extensions/<policy>/`: `context-compaction` and `session-orchestration` are production strategies, not privileged adapters. Each policy crate consumes the public API; a thin native entry point in its `native/` directory packages that same implementation for the trusted loader. A third party can keep its policy in a separate repository and use the same registration, manifest, scope and ABI checks. The independent consumer fixture is in `benchmarks/extensions/bookmark-fixture/`. Declaring a directory, building a library or returning a preview is not enabling a distribution.

Default and minimal distributions must select contributions by configuration/registration, not by branching on their identities in the runtime or clients. Before enabling these as defaults, verify parity for saved users, deactivation, replacement and historical display. A restart to load a changed native binary is not hot-swapping code. The operator grants access; a plugin cannot enlarge its own manifest ceiling.

| Production policy to extract or supply | Authoritative or protected mechanism that stays put | Demonstration before extraction |
|---|---|---|
| Context, compaction, transient/retrieved memory (`service/compaction`, `runtime/request`) | Logical history and item identities are immutable; effective request context is a separate typed projection. Bound reads, scope references, require source revision for activation and revalidate tool/opaque continuity. | Selection, pruning, enrichment/retrieval and budgeting change the **effective** request. Compare original history separately. Persist only an explicitly activated checkpoint, not every temporary hint. |
| Prompt composition and skills (`norte-code-prompts`, `service/prompt`, `service/skills`) | Authorization, precedence of mandatory instructions, provenance, cache lifetime and resource grants. | Two contributions compose deterministically; a removed skill no longer contributes future context. |
| Model routing, fallback, retry and evaluation (`service/inference`, `runtime/request`, `runtime/interceptor`) | Meter all inference through the SDK's real stack, enforce selected model capabilities, cancellation, retries, protected data and budgets. Terminal ownership stays in the host. | One permitted alternate route and a bounded recovery demonstrate the same contracts; a policy cannot claim an uncommitted success or retry forever. |
| Tool discovery/execution and integrations (`service/tooling`, `runtime/tools`, plugin registry) | Final-effect permission and confinement, registered tool identity, result and cancellation semantics. | An independent policy can narrow an offered tool; a context grant cannot execute a tool or bypass review. |
| Generic UI, custom presentation and observability | Durable storage/visibility and revision-bound action authorization; client renders a neutral view or text fallback. | Compare built-in and external contributions in the CLI/PTY. Historical messages remain legible after removal, and an observer cannot write. |
| Scheduling, orchestration and execution policy (`service/jobs`, `service/subagents`) | Supervision, isolated sessions, limits, lifecycle, identity and cancel/shutdown. A scheduled callback is not a retained controller. | An independent policy can choose manual or automatic continuation without duplicate work; the host enforces quotas and revocation for either one. |

The first migrations are the beginning, not the whole distribution. Each family below must ship a useful selectable policy rather than an empty package or an adapter with a privileged path.

| Family / migration owner | Product evidence still required |
|---|---|
| Effective context, prompts, memory and compaction | Configurable selection/pruning, scoped retrieval/enrichment, budget/cache provenance and stable instructions, enabled separately. Test a real inspected outgoing request vs its unchanged public transcript, across restart/conflict/cancel. |
| Model policy, recovery and evaluation | Permitted route or fallback, bounded retry and completion evaluation. Verify actual selected model/downstream attempts, errors, usage and no false terminal using a controlled provider. |
| Tool interception, restrictive approvals, skills and workspace policy | The external fixture registers a typed tool; show skill selection and a restriction applied in the real tool path. Denial from the host cannot be overridden. |
| Session orchestration, supervised scheduling/priorities and telemetry | Distinct supervised work policies and passive observation; match session/turn IDs, bounded status and deltas without revealing prompts/keys. Bench disabled/default/alternative separately from provider time. |
| Presentation and integrations | Interactive and text-only clients consume the same view; an authorized action uses the normal effect gate. A reader can query a scoped integration without inheriting arbitrary filesystem or network access. |

The runtime remains the authority for sessions, transactions, isolation, actual execution, hard budgets, permissions, cancellation, shutdown and recovery. A directory name or declaration is not acceptance for any row.


## Scoped context receipts

The bundled `context-compaction` package exposes both a read-only preview and
a separately granted explicit activation. The latter masks only plain,
correlated historical tool observations. The request path and canonical read
are independently observed, not inferred from a plugin callback.

A local Linux build with SHA-256
`59e99d500642bb4723983a61732b2d310e1bf73570e96cab267221809b6dd298`
passed `python3 -B benchmarks/extensions/context_projection.py --binary <norte> --backend <store>`
against memory (4 provider HTTP requests), JSONL (6) and SQLite (6). The synthetic
file had 3,391 bytes. The provider observed the original before activation and
the masked text under the same tool-call ID afterward. A separate client
retrieved exactly the original canonical item, with its original ID. On
JSONL/SQLite, after restart the provider received the original input until the
new generation explicitly reauthorized a replacement at revision 2. No model
call occurred during either activation. This is a receipt for that binary, not
for every subsequent edit or the untested native packaging path.

A separate `context-recall` policy uses this same snapshot and activation API.
It retrieves bounded exact-match excerpts from eligible old observations in
the current logical session and treats them as tool data. It is not global
memory, a new instruction level, or permission to read previous sessions.
The optional `--recall` path checks actual provider receipt of that second
policy's excerpt and a separately unchanged historical original. This witness
does not certify speculative background work or the replacement of legacy
automatic transcript compaction.

The two-policy `--recall` driver passed on local Linux executable SHA-256
`a94bca2e4a27c460399575a3af700b429ee198040e51444ab6fa8d039bf35469`:
SQLite 7 provider calls, JSONL 7, memory 5. Using a 3,421-byte fixture it
verified original observation → mask → no-match/no revision change → exact
bounded Unicode-capable excerpt from the original, with the unselected tail
absent and original call ID intact. The independently read original row was
unchanged. On both durable stores, restart suspended the effective policy
until a new authorized invocation committed revision 3. The memory driver's
first attempt encountered HTTP 409 while the previous isolated SSE controller
was still releasing its lease. The final driver waits up to five seconds
only on acquisition conflicts; it never retries an operation or forces takeover.

### Remaining extraction gates (not satisfied by either receipt)

- **Automatic projection:** `ContextStrategy` already has separate consumers:
  `Activate` in `extensions/context-compaction/src/activate.rs` and the external
  `CountObservations` in `benchmarks/extensions/bookmark-fixture/examples/alternate_context.rs`.
  These are examples, not required policies. Verify selection, denial without
  fallback and observable request differences on the candidate before retiring
  the legacy path guarded by `legacy_automatic_context_available` in
  `service/compaction.rs` and `service/construction.rs`. Missing provider usage
  is unknown, not a measured byte-based token estimate.
- **Freshness and authority:** race activation against a competing revision,
  removal and revocation. Recheck owner and grants on restart. Where supervised
  work is involved, also reject stale or cancelled results. This tests host
  guarantees, not a requirement to ship predictive compaction.
- **Prompts/skills:** core `service/prompt.rs` still controls prompt assembly;
  `prompt_revision.rs` stores and applies the reviewed revision. A general
  contribution must preserve mandatory instruction precedence, provenance
  and source limits and remain distinct from the privileged full SDK layer.
  Scoped retrieval of old tool-result data is not prompt composition.
- **Wider memory:** cross-session/global memory is neither implemented nor
  granted; the receipt selects proven coordinates only from this active graph.
  Limits (128 visible items, 16 replacement slots, 16 KiB total replacements)
  intentionally refuse over-limit inputs rather than retrieving a broader scope.

## Recheck an external consumer (Linux, not a pass receipt)

**Transport gate:** these historical integration scenarios require more than a
text prompt. Do not treat their drivers as current commands until ported and
verified with the candidate. The host needs authenticated action dispatch,
private per-controller review, scoped history and observation, and revocable
session capabilities. A stream position is not a plugin state revision or
a grant to read a session. Check native loading independently of delivery.

Use the same candidate, compiler, target, features and compatible allocator
for the CLI and trusted native fixtures. The ABI 13 bookmark receipt is
historical. ABI 17 replaces transport-owned turn and job types with host types.
Rebuild ABI 16 plugins even if serialized values match. Matching the number alone
does not make a Rust library compatible or sandbox it. Run from the repository
root with `BIN` set to the absolute path of the candidate CLI. Use synthetic
loopback data, no live credentials, and Python assertions enabled.

```sh
set -eu
: "${BIN:?set BIN to the candidate norte executable}"
unset PYTHONOPTIMIZE
d=benchmarks/extensions
f=$d/bookmark-fixture
t=$(mktemp -d)
cargo build --offline --locked --manifest-path "$f/Cargo.toml" --target-dir "$t" --lib --example alternate_context
bookmark=$t/debug/libpublic_bookmark_fixture.so
alternate=$t/debug/examples/libalternate_context.so
git rev-parse HEAD
sha256sum "$BIN" "$bookmark" "$alternate"
for store in memory jsonl sqlite; do
  python3 -B "$d/bookmark.py" --binary "$BIN" --fixture "$bookmark" --backend "$store"
done
python3 -B "$d/context_strategy_swap.py" --binary "$BIN" --fixture "$alternate" --compose-guidance
python3 -B "$d/composition_reload.py" --binary "$BIN"
```

- Bookmark: require one CAS winner, namespace separation, explicit denial
  without grants and removal/reinstall across restarts. Only JSONL and SQLite
  should preserve state. A missing library is not a denied operation.
- Strategy swap: one SQLite session, seven stages with service restarts, six
  provider calls per stage, and zero native summaries expected. Compare the
  bundled mask with the external count. The original must survive when only
  the external read grant is withheld, when the tail is protected, or when
  the transform grant is withheld; the count must return when read is restored.
  Compare outgoing tool results by call ID and original historical items by ID
  and value. Neither guidance nor edits may rewrite the source.
  This is an explicit composition, not the default profile or a RAEP 2
  client parity test.
- Reload exercises bundled contributions in one live daemon. It does not
  prove in-flight revocation for the external library. Separately require
  pending work to lose authority on owner/generation change, and assert that
  scoped API inputs omit synthetic credential sentinels and private history.
  Do not infer these checks from a successful swap or bookmark run.

For an optional cost control, run `phase_cost.py` as described in the
[fixture ledger](../../../benchmarks/extensions/README.md) with that bookmark,
matching OTel host and SQLite. Discard a separate warm-up pair, then use 20
alternating pairs per case. Retain raw times, failures and hashes; report
sample count, median and p95 per case and condition, not a pooled percentile.
This measures residence, not active projection. For active cost, separately
pair identical seeded histories with policy disabled/enabled, verify actual
provider inputs and call counts, and exclude no-op runs from active estimates
while reporting them. Distinguish provider, host and client latency.

## Fixed operator recipes

A trusted native plugin can submit an operator-defined recipe from its existing
authenticated private action with `SessionOperations::submit_fixed_recipe`.
It passes a recipe ID and a work key, not prompt text, a model, an endpoint or
credentials. The extension must declare `supervise_jobs` and receive it in the
effective parent profile; it cannot register its own recipe. There is no new
RAEP endpoint or built-in command. The external CI fixture supplies the action.

The `fixed_recipes` map is empty by default. Define it only in the operator's
service configuration, not a workspace overlay. Each definition names the
extension owner, parent and delegated child profiles, a route in the operator's
file catalog, and fixed `system` and `task` text. The child must use the
declared route and a closed profile: recipes refuse effective extensions,
fallbacks or other unclassified sources of execution. There are no tools,
media downloads, auxiliary summary calls or automatic retries in that child.

An accepted job waits within the existing supervisor. Repeating the same
recipe and key can read its receipt, never authorize a second send. Changing
the recipe under the same key is not resubmission. Loss of the original
controller or plugin generation can withdraw pending work even while capacity
is occupied; it cannot retract a request already passed to the transport.
A persisted receipt does not restore authority or replay work when the daemon
restarts. This is not a priority-aging or fairness guarantee.

The native plugin interface is identified by `norte_code_plugin_host::PLUGIN_ABI_VERSION`.
Rebuild trusted plugins against the same host dependencies and restart the daemon.
The loader checks the version before looking up the plugin factory. Opening a
shared library can run native initialization; this check is not a sandbox.
