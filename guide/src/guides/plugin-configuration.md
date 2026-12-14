# Composition, grants and session actions

Installation, activation, and permission to act in one session are three
different decisions. Installing a library is a trust decision. An active
extension can declare commands without receiving permission to read history or
write even its own state. A detached observer is not a controller.

## Inspect a complete candidate before loading code

Supply the **complete** candidate set of JSON manifests, including required
dependencies. `norte service plugins plan` reads the configuration for the
current workspace and prints dependency order, strategy winners, and which
operations the selected agent profile permits. No library is loaded, no daemon is
contacted and no configuration is changed. This is a simulation of the
declarations you supplied, **not** an attestation of installed native code.

For example, put the following in `public-bookmark.json`:

```json
{
  "api_version": 1, "plugin": "public-bookmark", "revision": 1,
  "capabilities": ["read_history", "observe_session", "read_state", "write_state"]
}
```

```sh
norte service plugins plan public-bookmark.json
```

A required dependency pins an exact public revision, e.g.
`"requires": {"formatter": 1}`. An optional dependency may be absent; when
present it must match its declared revision. Cycles, conflicts, duplicate IDs,
incompatible contribution classes and unresolved exclusive strategies reject the
candidate. Dependencies always come first. Among ready plugins the lower
operator priority wins, then the stable plugin ID, **never** file discovery
order. Version 1 accepts up to 256 manifests; each file is at most 64 KiB.

## Select a strategy and grant operations

Operator choices belong in the trusted user `service.json`, not the project.
The stock server packages selectable policies in `extensions/<policy>/`.
To select the packaged context-compaction extension, add this to the **top level**
of the trusted service file:

```json
{"plugin_composition":{"bundled":["context-compaction"]}}
```

Packaged selection grants nothing. For an exclusive strategy, choose an active
owner under `plugin_composition.strategies`; a priority only changes ordering.
An empty `bundled` list selects no packaged extensions. Changing selection does
not rewrite session history.
If a previously packaged extension has been retired, remove its ID from
`bundled` and any strategy selector naming it before starting the service.
Unknown packaged IDs are rejected; the host does not silently widen or guess
the selection. Existing transcripts stay readable as ordinary tool calls and
results, and the service does not restore retired application state.

In the appropriate agent profile in that same file, grant the operations the
operator actually wants. Example profile fragment:

```json
{
  "plugins": {
    "public-bookmark": {
      "capabilities": ["read_history", "observe_session", "read_state", "write_state"]
    }
  }
}
```

No capabilities are granted by default. A workspace can narrow, but not widen,
the trusted profile for **the same agent and plugin**. `read_history` is
paginated public history, not raw model continuity. `observe_session` is a
bounded lifecycle feed. State reads/writes target only the extension's
namespace for the bound logical session. Writes include the previously observed
revision; on conflict, reread and decide rather than blindly replaying the write.
Granting state operations does not also permit a plugin to append user-role messages.

## Call a session action

The live CLI uses the trusted user's configured service, not a workspace URL.
Use it on an existing session that you may control. If another client already
controls that session this command fails rather than forcibly taking over.
No failed online action falls back to an offline operation.

```sh
norte service plugins --live run --session "$SESSION" public-bookmark get
norte service plugins --live run --session "$SESSION" public-bookmark save 0
```

These commands require the independently installed bookmark fixture or another
extension declaring the same action. Use the revision returned by `get` when
updating existing state.

## Routing without changing providers

To allow an alternate model after transient failure, explicitly select
`inference-policy` under `plugin_composition.bundled`. Its
`select_inference_route` grant and the host's allowlist are **both** required.
For example, `"fallback_models": {"reviewer": {"internal": ["backup"]}}`
in the composition permits the `reviewer` profile on provider `internal` to
select its configured model `backup`. These are operator-defined catalogue
IDs, not URLs. The policy cannot choose another provider, supply credentials,
extend the retry budget, or raise the initial output ceiling. Removing the
grant leaves normal same-model retry behavior. `evaluate_inference` grants
only metadata-based recovery and completion proposals. A policy can stop
an otherwise successful result but cannot publish a terminal event.

`conserve-output` is a distinct SDK-layer policy: with its separate
`apply_inference_layer` grant, a known output ceiling is halved (rounded up);
an unknown limit stays unknown. Granting this capability to a trusted native
extension permits it to **read the full prepared request**. It does not grant
tools, session writes or permission to publish synthetic provider results.
`require-public-text` uses only `evaluate_inference` and is intentionally
optional for profiles that can return media or no visible text.

## Optional prompt guidance

Select `prompt-guidance` in `plugin_composition.bundled` and grant
`contribute_prompt` to that plugin on the intended agent profile. The stock
policy asks the model to distinguish verified findings from assumptions.
Third-party policies declare a static `prompt` fragment in their manifest.
Authorized fragments follow the same resolved order as other contributions.
They are ordinary user-level context in the outgoing request, not system or
developer instructions. They do not change the transcript, read history,
receive a model callback, or grant permission to a delegated profile. A profile
without the grant does not contribute guidance.

## Follow-ups to supervised children

For an agent already allowed to call `child_work` and granted `supervise_jobs`,
`message_child_work` separately authorizes follow-ups to that plugin's own work
in the same logical parent session. The initial child task must have completed
successfully and its session must still accept input. The tool addresses the
original work key, not an arbitrary child session ID:

```json
{"operation":"message","key":"review-docs","message_id":"source-check","text":"Verify the cited example against the fixture."}
```

Repeat the same message ID and text if an accepted response is lost. The same
ID with different text is rejected. The receipt refers to queue admission,
not execution or a successful child response. Receipt retention is bounded;
the host stops accepting new IDs rather than silently forgetting accepted IDs.

## Select a synchronous summary recipe

An operator can select the bundled `context-compaction` summary instruction
without changing automatic masking or adding a new model route:

```json
{
  "plugin_composition": {
    "bundled": ["context-compaction"],
    "strategies": {"context.summary": "context-compaction"}
  }
}
```

Grant `guide_compaction_summary` for the `context-compaction` plugin in each
profile that may use the recipe. Before constructing the scratch inference,
the host admits the active plugin generation. A selected but ungranted recipe
fails that compaction; it does not fall back. Without a strategy selection,
the existing summary instruction applies. The recipe supplies a bounded
literal instruction only. Model selection, retained and pinned items, history,
usage, cancellation, and canonical publication stay under host control.

## Nominate an additional retained input

`context.retention` is a separate strategy, independent of `context.summary`.
Select `"context.retention": "context-compaction"` under
`plugin_composition.strategies` and grant `select_compaction_retention` for
that plugin in the intended agent profile. The bundled policy nominates the
oldest eligible plain user input outside the mandatory retained set.

The policy receives bounded local tickets and encoded sizes, not transcript
text. It can nominate at most one exact row. It cannot delete, rewrite or
reorder anything already retained. The host checks candidate identity, pins,
provider continuity, model window and the full materialized seed before
publishing. The additional byte ceiling is deliberately conservative and is
not an estimate of provider tokens. A selected strategy without its grant or
with an unknown window fails closed; it does not use the legacy fallback.
