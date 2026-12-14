# Public extension acceptance

Exercise public operations from outside the application. A plugin fixture must not open the session store, construct a private service, impersonate an event publisher or depend on RAEP internals. The **driver**, not the plugin, owns each temporary HOME, fixture peer, loopback provider, restart and independent observation. Native plugins are trusted code built with the same ABI and compiler as the host; this is an API contract test, not a sandbox.

| Case | Positive witness | Counterexample the test must detect |
| --- | --- | --- |
| Bookmark | A separate consumer reads two bounded pages, observes an event, saves a schema-versioned bookmark by CAS, then reads it from the same session. | Wrong revision, another session, disabled grant, or retired action cannot change the winner. Reopening SQLite/JSONL keeps state; restarting memory does not. A callback alone is not proof of persistence. |
| Compaction | The fixture provider sees the selected request-only projection; an independently attached client still reads the original canonical history. | A cancelled/revoked/stale prepared checkpoint cannot replace one for the newer head. Missing usage is not an estimated token count. |
| Independent versioned state | Two clients race revisions; one state wins. A generic view reads the winner; removing the contribution withdraws its action without erasing history. | A successful last-writer-wins overwrite or an old handle writing after retirement is a failure. |
| Child orchestration | The parent ends while a real child is held. With no UI or SSE attached, releasing the child triggers a **different** parent turn. A fresh terminal recovers both answers, then explicitly takes control from a peer. | A child status badge, an in-process event subscriber, or a display that never lost its controller is not a terminal or takeover witness. This counts as **plugin** coverage only when the tool and job actually originate in the extension; built-in execution is a control. |

## Controls and measurement

* [Real TUI + SQLite](../replay-latency/README.md): run the matched `autonomous.py` live and detached commands on an identified binary. Preserve raw stage receipts outside the checkout. This is the host/client/UI baseline, not proof of a plugin.
* [SDK transport + host ledger + client](../README.md#sdk-transport-model-and-client-stream-timing): retain separate clocks for headers/body, decoded output, visible text, terminal and render. `c2ce1bbb` baseline: 9/9 loopback samples, three cases per store; one sample per cell is correctness evidence, not a performance distribution. Operator can enable the SDK transport sink; stock binaries do not install an exporter.
* An enabled/disabled comparison needs the **same binary**, workload, storage, seed and caps, an independently observed enabled contribution, and raw attempts/failures for both conditions. Do not subtract two non-nested spans and label the difference plugin overhead. Instrument dispatch directly, or report only matched end-to-end differences and describe confounders.
* [Live model smoke](../live-storage/README.md) is separate: historical 14 downstream turns plus three backend restart checks, not a provider-side timing trace. No network credentials or live models are required by these acceptance tests.

A pass in one row does not imply an unimplemented row or another backend passed. Document the binary and fixture hashes, expected/actual coverage and which condition stopped a failed run.

### Bookmark

On Linux, compile the independent fixture with the same Rust toolchain, ABI and dependency versions as the host, and pass the resulting trusted library to the driver:

```sh
cargo build --offline --manifest-path benchmarks/extensions/bookmark-fixture/Cargo.toml
python3 -B benchmarks/extensions/bookmark.py --binary /path/to/verified/norte \
  --fixture /path/to/libpublic_bookmark_fixture.so --backend sqlite
```

Repeat with `jsonl` and `memory`. Every invocation creates a new CLI home and private service. The loopback provider requests the typed `bookmark_read` tool and checks that it returns the same revision and item as the CAS winner. Command invocations make no model calls. The driver checks the private view and explicitly activates its one-use refresh action. After removing the fixture and restarting, a new turn must no longer advertise its tool. Use `--terminal` with SQLite or JSONL to inspect the private view in a real tmux terminal. The driver races two writes at revision zero, checks the stored winner from the same session, checks an independent namespace, and reopens the service. A missing plugin or grant must not be interpreted as a successful empty bookmark.

The same fixture also attempts a read under an operator profile with no grants. A genuine HTTP 403 is required: success, missing output or a generic error does not count. To exercise an independent read-only compaction contribution alongside bookmark, pass `--preview /path/to/libcontext_compaction_native.so`. Preview reports counts only; it does **not** apply a projection, change canonical history or add a model call.

The removal/reinstallation check crosses explicit daemon restarts; it does not test hot revocation. In JSONL and SQLite the driver requires the same session, complete canonical history across each restart, the same saved bookmark and a stale CAS rejected without changing the revision. While absent, the model must not see the tool, the host must not list the slash command, and attempted reads and writes must be denied. Memory is a fresh-state control, not a persistence receipt.

**ABI 13 reinstall receipt (Linux).** CLI `2da49facf8d8d09c49f301e3dd9500519e10c60deeb905ac7ac4ab7dcc61a72a`, external library `a5e037e372fe07cb473cfd6dacdcaa4b65477c1ffcd897cbc6d2e2929be44314`, driver `7f5fa5f0812c6b677e2413ec7a4ae14dd618014d096f3060c86b08d910adc4f5`. Memory, JSONL and SQLite passed with these exact inputs. Only SQLite used `--terminal`. The installed-but-ungranted profile returned HTTP 403. With no native registry the removed command returned HTTP 503 for both reads and writes, exactly like an unknown name; independent checks confirmed the host remained available, no command was listed and no model tool was advertised. After reinstall, both durable stores preserved the original CAS winner and refused stale writes; memory correctly returned empty state.

After a restart, the driver calls `norte service plugins --live run --session <id> public-bookmark get` through the real user CLI, which negotiates its own private controller rather than borrowing one from the test.

For a paired **resident but not invoked** plugin comparison on the OTel host, use `python3 -B benchmarks/extensions/phase_cost.py --binary /path/to/norte --host /path/to/otel_bench_host --fixture /path/to/libpublic_bookmark_fixture.so --backend sqlite --iterations 2`. The driver verifies that the plugin is loaded and exports the expected action, or that no plugin is installed for the baseline. It alternates test order, reuses the same SDK/ledger/client phase checks and reports every attempt. This does not time child orchestration, invoke an SDK layer or demonstrate the cost of 100 observers.

### Historical checklist receipts (retired, not current acceptance)

Local reference: Linux executable SHA-256 `a94bca2e4a27c460399575a3af700b429ee198040e51444ab6fa8d039bf35469`;
driver SHA-256 `efbe618b34a139e72283c11408ecff00bc3964e2526c45a16334c1c5658cdc8e`.
Three independent isolated runs passed: memory, JSONL, and SQLite with the real tmux terminal.
Each run made exactly three local fixture requests: one checklist call, its result continuation, and
one separate no-grant profile check. The CLI read the same revision after JSONL/SQLite reopen;
memory reopened empty. The SQLite terminal displayed the task list, revision and completion marker.
This scopes the claim to explicitly selected packaging, not default selection, full-workspace CI or live-provider latency.

### Bundled session orchestration and terminal takeover

Use the stock binary and an isolated SQLite service. The model must actually be offered and invoke the bundled extension's `child_work` tool; the legacy `spawn_agent` control is a different workload. Both commands require exactly one real child, the first parent terminal while the child is held, a distinct continuation with no clients, replay in an observer TUI, an explicit takeover, and a successful new write.

```sh
python3 -B benchmarks/replay-latency/autonomous.py --binary /absolute/path/to/norte --mode detached --takeover --orchestration --takeover-readiness host
python3 -B benchmarks/replay-latency/autonomous.py --binary /absolute/path/to/norte --mode detached --takeover --orchestration --takeover-readiness client
```

`host` sends keys as soon as the host journal grants control. `client` also waits for the terminal's controller status and observes the entire synthetic phrase in the composer before pressing Enter. A grant is not a client input-ready barrier. The driver records only expected-fixture text fragments and bounded status counts, not arbitrary prompt content.

| Linux debug binary SHA-256 | Readiness / observations | Full end-to-end result |
| --- | --- | --- |
| `59e99d500642bb4723983a61732b2d310e1bf73570e96cab267221809b6dd298` | Immediate on host grant | 1 pass / 0 failures |
| `a94bca2e4a27c460399575a3af700b429ee198040e51444ab6fa8d039bf35469` | Immediate on host grant, including diagnostic repetitions | 2 passes / 3 failures |
| Same `a94bca2e…` | Visible client takeover toast, exact phrase observed in composer, then Enter | 1 pass / 0 failures |

All five immediate attempts on `a94bca2e…` verified the child, detached continuation, both reopened responses and host grant. Only the subsequent control write was intermittent. In one failure, the provider received `eply to the controller check.` (29 characters) instead of the intended 30. The host accepted input and committed a new terminal, but neither the provider nor the journal contained the expected reply. This is not evidence that the TUI simply missed rendering a committed response. Waiting for the client is a separate control condition; its pass does **not** establish a fix for the immediate-input race. The persisted client-mode driver uses the controller status instead of the transient toast.

### Integrated CLI distribution checkpoint

Stock Linux CLI binary SHA-256 `4510086981c9a60ee5e934e0943317fe7c9ccc4c9c242e71557e4d1118c6711b`. The executable supplies packaged policy registrations to RAEP; the production dependency check also passes with no dependency from RAEP or the runtime to application policy crates.

| Fixture | Observed result on this binary |
| --- | --- |
| Historical, retired: `task_planning.py --backend sqlite --terminal` | Scoped model tool and independent CLI read agreed on persisted state; terminal displayed the replacement view. |
| `context_projection.py --backend sqlite --recall` | Seven provider requests; bounded masking and recall changed only effective context. Original row and ID survived restart; a new grant was required. |
| `inference.py` | Four cases and six requests. The ungranted profile stayed on the initial model/output cap; the granted profile used the permitted alternate and smaller cap. Empty output was rejected only when the final policy was granted; the durable terminal then was not completed. |
| `review_tools.py --skills` | Fourteen requests: tool and skill visibility narrowed, attempted writes were refused even with baseline permission, and an authorized read still worked. |
| `autonomous.py --mode detached --takeover --takeover-readiness client --orchestration` | One child, detached continuation, resumed transcript, explicit controller confirmation and complete follow-up prompt received. |

These are real host/CLI or terminal tests against loopback providers. They do not certify a native third-party binary, all compatibility paths, automatic compaction or the full release suite.

### Takeover draft checkpoint

On CLI binary `cba8fc4e1c62bd8cc8adbf5bf52584a93da5dd65eb8e08f094d5cb05065a124c` driver `749608c29d0049e512eb5b6a2d553c2087f9becc818c9af9a809a315993c6188`, the bundled orchestration probe ran with `--takeover-readiness draft`. It typed early after the host grant, waited for client control and full composer text before Enter, and recovered all 30 of 30 characters at the provider; a durable reply then rendered. Enter before actual client control is intentionally not replayed. The runtime library suite reported 390 passed, 0 failed, 2 ignored. This is not a full workspace or CI result.

### Removal and automatic-context checkpoint

Stock Linux CLI binary SHA-256 `7ca291c885d8f5fddfbb2cec69466092e4ac1b552adef5dc71ff2ec3cc08cc77`.
All model traffic in these observations went to local fixture servers.

* Automatic context (SQLite): idle, eager, and no-reported-usage passed with six requests each. Masks before/inside/after the relevant turn were respectively `F/F/T`, `F/T/T` and `F/F/F`; the independent canonical row ID was unchanged.
* Manual context and scoped recall (SQLite): seven requests; original row and ID survived restart, and reactivation required a new grant.
* Bundled session orchestration (SQLite): one child continued without an attached client, the parent resumed and rendered both replies, and Alt+C accepted the early draft intact before the controller wrote a new turn.
* Inference routing/layer/evaluation and tool/skill policy probes passed against known loopback responses; the restrictive review lane issued fourteen calls.
* Credential-free storage replay passed all fifteen failure, cancellation, and recovery cases with the same binary.

The independently built native fixture SHA-256
`b8c182c0591b483d6a5b3fe4c3959aa99fbce8dfb71b8d1ecaa6bf28426a3c06`
passed in memory, JSONL, and SQLite with this CLI. In each case the typed
model tool read the winning revision, the final reply contained the expected
public state, an isolated profile was denied, and retiring the library removed
the tool. The SQLite run also verified the view in a real terminal. No
request contained retired application tools or their system prompt content.

These receipts cover the named end-to-end entry points, not complete workspace CI.

### Prompt guidance and supervised follow-ups

```sh
python3 -B benchmarks/extensions/prompt_guidance.py --binary /absolute/path/to/norte
python3 -B benchmarks/extensions/child_messages.py --binary /absolute/path/to/norte
```

Both drivers use private SQLite services and loopback inference. The prompt
probe inspects the privileged request prefix and the literal guidance across a
real tool round and a later turn, then removes the profile grant on restart and
compares public history. The child probe compares granted and denied profiles,
retries the same message before and after service restart, and rejects reuse of
its ID for different text. It compares actual child requests with durable
history. Neither probe claims exactly-once model execution after a crash.

Linux debug binary `b9d690758d3948a7fa9ecaabde6c78ad6e726d007e6f3936360a4198b2ba8e9a`
passed both drivers. The prompt witness saw four provider requests; the
supervised-child witness saw eight parent requests per profile and one child
request without the grant versus two with it (initial task plus one follow-up).
Both runs checked durable history after reopening the service.

### Minimal distribution

Run `python3 -B benchmarks/extensions/minimal_distribution.py --binary /path/to/norte`.
The fixture selects no optional bundled extension and gives its test profile
exactly one tool, `read`. On local CLI digest
`b9d690758d3948a7fa9ecaabde6c78ad6e726d007e6f3936360a4198b2ba8e9a`, memory,
JSONL and SQLite each completed one authorized file read and made exactly two
loopback requests. The canonical history matched across restart in both
persistent stores. Memory is not durable. Configuring only an empty bundle,
without narrowing the profile's tool selection, still advertises legacy tools
on this binary; that control did not satisfy the minimal acceptance assertion.

### Composition, evaluation and recovery receipts

Linux debug binary `038578ecb97c9c9269502ef875e6e5e421ecec4033eba226ac27a28f75fe5dbc`
passed real loopback acceptance:

* The minimal composition passed again in memory, JSONL and SQLite.
* In seven SQLite provider requests, `prompt_guidance.py --turns` replaced
  conditional guidance with static guidance on the same saved session,
  restored it and revoked its grant. The host prefix and canonical history
  were unchanged. The implemented anchors are initial input, first follow-up
  and first follow-up after covered tool work, not arbitrary prompt access.
* The same one-cent receipt mismatch completed with evaluation disabled and
  was stopped with evaluation enabled. The correct receipt completed with
  evaluation enabled. Each case used a single provider request and terminal.
* The isolated daemon was killed at three witnessed boundaries. An accepted
  queued item ran once after reopening; a dispatched item returned an
  indeterminate outcome on retry without another provider request; a durably
  settled item did not duplicate. This digest covers newly identified queue
  entries, not recovery of ambiguous older entries or exactly-once effects.
* The service installed the SQLite index and the production-query fixture
  measured 105 VM instructions for the same two-frame suffix after all
  three unsequenced prefixes. See [SQLite VM work](../replay-latency/sqlite-vm.md).
* The [SSE pressure fixture](../replay-latency/slow-observer.md) forced real lag
  on one socket; another session completed and the busy session's fast
  controller received the full output. The WebSocket path remains separate.

The independent ABI-10 bookmark library
`df522327cb6ebbfa257aa659dc8ae23127e784013086eca388b58ca2e9419dff` was built
against matching dependency versions and passed the tool/CAS/private-action,
denial, removal and restart checks on the same CLI in all three stores.
The same CLI passed the real offline PTY startup, typing, resize and restore
probe and the detached autonomous continuation plus Alt+C takeover probe.
These are separate receipts from the policy and crash checks, not full CI.

A separate upgrade witness used the older CLI
`b9d690758d3948a7fa9ecaabde6c78ad6e726d007e6f3936360a4198b2ba8e9a`
to leave an ambiguous unkeyed entry in a real private SQLite FIFO. CLI
`905908bcc2a9821bb9486caa14e1bceddcb088570288ae62811021cd53f1e32e`
reopened it. The duplicate returned an indeterminate result; an independent
legacy wake returned `CHILD_MESSAGE_REVIEW_REQUIRED`. The entry stayed in
order, no extra child provider call occurred, and public history remained
readable. Quarantine preserves evidence and stops automatic replay; it does
not prove a prior execution's outcome or automatically reconcile that row.

### Synchronous summary recipe

`python3 -B benchmarks/extensions/summary_recipe.py --binary target/debug/norte`
exercises the real SQLite service and loopback provider. On Linux CLI
`f2ac4a4a9c9511ea04d6cfd634aed8cc0dd1a61d77e1184f428c17bd2be3722a`, the
selected and unselected controls each made one scratch call and reopened the
result. The selected request used the declared instruction. A reopened
profile that no longer grants the strategy made zero scratch calls and retained
its history. This is instruction selection in the synchronous summarize path,
not replacement of retention or speculative compaction.

### Protected retention nomination and group observation

Linux CLI `cdf833082352f8eddd39188eb66efc2b08feba9e15d9ebafe960a1c19be8b977`:

* `retention.py` compared selected and legacy compaction. Both made one
  scratch request, kept the pinned row and preserved the eight original
  IDs and their order after SQLite reopen. The selected strategy additionally
  kept the oldest eligible input in model context; legacy omitted it. Denied
  access, an unknown window, and a provider-bound tool call each made zero
  scratch requests and left canonical history unchanged.
* `group_status.py` observed one completed real child and one unknown key.
  `any` reported its terminal condition true; `all` reported false. Caller
  order was preserved, and grouping made no extra child requests. This is
  read-only observation; it does not wait, wake work or imply fairness.

### Switching between independent automatic context strategies

`context_strategy_swap.py` checks exclusive ownership of `context.automatic`.
The packaged `context-compaction` policy masks older output; an independently
compiled native policy, `count-observations`, replaces eligible output with a
line count. Both remain installed throughout. To build the test-only library
and run with a matching ABI and exact dependency versions on Linux:

```sh
cargo build --locked --offline --manifest-path benchmarks/extensions/bookmark-fixture/Cargo.toml --example alternate_context
python3 -B benchmarks/extensions/context_strategy_swap.py --binary /path/to/norte \
  --fixture /path/to/debug/examples/libalternate_context.so
```

**Verified receipt.** CLI SHA-256 `a8fc34ab6ee87dfe7e269bdebc8ce5fdd9e36fa375f6a8837d60ba2decd4d2fb`;
native library `1251942a626de5cf25e2e261f5c9314e13f42e2fb13abfb971dcb5dfe8b8b110`;
driver `80e33d9569d686ce698d05897feefc96a6151712a234f670c44c86cc6114a710`.
One SQLite session crossed four configurations. The loopback model saw the
official mask, then the external count, then the complete original tool
output with the external owner selected but its transform grant withheld,
and finally the official mask again. In the denied phase neither the
still-granted official plugin nor the native summarizer ran as a fallback.
Each phase used six loopback provider requests (24 total; zero native summary
calls). All four canonical source rows retained their original bytes and IDs;
the public history matched across restarts. These are configuration changes
at daemon restart, **not** a test of hot replacement or in-flight revocation.

The Linux CI variation adds `--compose-guidance` to the same command. It
also selects static prompt guidance with the official mask, then conditional
turn guidance with the independent count strategy. With both effective grants
withheld it expects the original tool result, no guidance, and no native
summary. All four phases preserve the protected system/developer prefix and
canonical source rows; authorized guidance appears only on the user-data
side of the request, never in canonical history. This compares two explicitly
configured compositions in one restored SQLite session, not every default or
a joint swap of inference, context and orchestration.

### Same-owner state schema migration

`bookmark_upgrade.py` runs the original bookmark and a different ABI-compatible
fixture binary under the same plugin identity, with daemon restarts between
installations. On SQLite and JSONL it checks that removing the plugin leaves
canonical history readable; granting read but not write leaves the old state
at revision 1. A permitted migration converts the data explicitly via public
CAS, preserves its source ID and sequence, and does not write again on a
repeated request. An independent session with an unknown schema keeps its
original bytes and revision on rejection and after reopen. No model is called
during any migration. These are plugin-owned migrations on reinstall, not
automatic host migration, hot replacement, or recovery from a mid-write crash.
