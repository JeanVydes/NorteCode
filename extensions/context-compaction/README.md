# Context compaction extension

This crate consumes the **public plugin API**, not the agent service. Its first
action, `Preview`, requests only `ReadHistory`. It does not change an outgoing
model request, write a checkpoint, run a background job, or enable a default.

The policy accepts a chronological snapshot of public history. It considers
only old tool-result text with a uniquely identifiable preceding call in the
same turn. It never proposes removing a call, changing its ID, or overwriting
the transcript. The operator can choose a fixed omission marker or a bounded
UTF-8 excerpt. Recent turns and other content stay intact. If permitted
reductions cannot meet the budget, the action returns no proposal. Counts are
visible **UTF-8 text bytes**, not provider tokens or the model's whole context.

The preview follows at most four pages of 32 items. Reaching a historical gap,
stale snapshot, oversized item, or that cap does not fall back to another API.
Its reply contains counts and the outcome, not tool output or conversation text.

The trusted native sample under `native/` exports the portable extension with the
host's normal ABI macro. Its `/context-preview` command uses a 256-byte visible
text budget and retains the latest numbered turn; callers constructing `Preview`
directly may choose other limits. Neither packaging form requires a provider key.

## Explicit activation

`context-activate [visible-bytes]` reads the public request snapshot and proposes
a bounded set of changes. The host must grant `read_history`, `read_context`
and `activate_context` separately. Preview still needs only `read_history`.
The host rechecks the selected graph, source, active revision, eligible slots
and generation under session admission before saving. Conflicting proposals
cannot both activate. The request builder rechecks the grant and edits an
ephemeral copy before ordinary provider continuity handling. A persisted owner
name is not authority: a fresh process needs a new authorized activation.
This explicit path does not itself run a background job or replace legacy
automatic compaction.

From the repository root, run this wire/transcript comparison against a current
host binary:

```sh
python3 -B benchmarks/extensions/context_projection.py --binary /path/to/norte --backend sqlite
```

Optionally add `--library /path/to/libcontext_compaction_native.so` to select
an independently built native contribution instead of the bundled package.
A real file-tool call must reach the fixture provider; after activation a later
request must carry the mask with its original tool call ID, while an independent
client still reads the identical original transcript item. This driver does
not report a pass when a fixture is missing or only the preview was loaded.


## Automatic request projection (optional)

Selecting this package for `context.automatic` lets a session apply a
request-only policy without running the manual activation command. Installation
alone does not enable it. Configure both the named strategy and the agent's
`read_history`, `read_context` and `transform_context` grants, with compaction
enabled in that agent. No `activate_context`, private state, job grant or raw SDK
layer is needed. For example, in the service composition:

```json
{"bundled":["context-compaction"],"strategies":{"context.automatic":"context-compaction"}}
```

When the latest provider has actually reported **both** input and output usage
and their total crosses the configured fraction of the known model window,
the policy proposes masking eligible old tool observations. It never converts
characters or UTF-8 bytes into estimated tokens. The scoped public window,
slot and replacement limits still apply. No edits are proposed for ambiguous
or protected source, unavailable measurements or an exceeded limit. Model
request construction and hard provider checks remain the host's responsibility.

In `idle` mode the first safe selection for a turn is retained during its tool
continuations. In `eager` mode every model request is independently eligible,
including after a tool result. Both modes preserve tool correlation and
canonical history. A manual authorized projection, when applicable, takes
precedence. An explicit checkpoint is durable; this automatic plan is not.
The older automatic summary path remains for sessions that did not select and
authorize this strategy. This is not supervised speculative summarization.

For a loopback wire/transcript comparison:
```sh
python3 -B benchmarks/extensions/automatic_context.py --binary /path/to/norte --mode idle
python3 -B benchmarks/extensions/automatic_context.py --binary /path/to/norte --mode eager
python3 -B benchmarks/extensions/automatic_context.py --binary /path/to/norte --mode eager --omit-usage
```
