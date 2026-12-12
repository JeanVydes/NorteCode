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

For example, put the following in `task-planning.json`:

```json
{
  "api_version": 1, "plugin": "task-planning", "revision": 1,
  "capabilities": ["read_history", "read_state", "write_state", "run_session_tool"],
  "contributions": {"tasks.board": "strategy", "tool.todo": "strategy"}
}
```

```sh
norte service plugins plan task-planning.json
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
To activate the packaged task board and choose it as the owner of `todo`,
add the following to the **top level** of the trusted service file:

```json
{
  "plugin_composition": {
    "bundled": ["task-planning"],
    "strategies": {"tool.todo": "task-planning"}
  }
}
```

Packaged selection grants nothing. Add the matching agent profile grants
below. An empty `bundled` list selects no packaged plugins; remove strategy
selectors for extensions you no longer select. Changing the trusted
configuration does not rewrite old session history.

For example, if two active plugins both declare the `tasks.board` strategy, a
host can choose one with `{"plugin_composition":{"strategies":{"tasks.board":"task-planning"}}}`.
A priority changes order, not ownership of a strategy. Select only active
owners; remove obsolete selectors when changing the candidate.

In the appropriate agent profile in that same file, grant the operations the
operator actually wants. Example profile fragment:

```json
{
  "plugins": {
    "task-planning": {
      "capabilities": ["read_history", "read_state", "write_state", "run_session_tool"]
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
norte service plugins --live run --session "$SESSION" task-show
norte service plugins --live run --session "$SESSION" task-set 0 \
  '{"todos":[{"content":"Check the release notes","status":"pending"}]}'
```

Use the revision returned by `task-show` instead of `0` for an existing board.
Before this extension has saved state, `task-show` can display the last
verifiable legacy checklist without changing anything. `task-import`
explicitly preserves its visible text, including multiline tasks, without
interpreting private tool arguments or rewriting conversation history. An
explicitly empty saved list takes precedence over older history. Unknown
application schemas, unavailable history, and stale revisions are not silently
treated as empty. On a session with no visible checklist or no extension
installed, prior public transcript messages remain readable.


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
