---
name: norte-code
description: Use and configure Norte Code. Read this first, then the resource it names for service.json, the provider and model catalogue, or cli.json.
metadata:
  version: "2"
---

# Norte Code

Norte Code is a terminal coding agent. A background service owns sessions,
configuration, the provider catalogue and tool execution; the `norte` CLI and
the TUI are clients that attach to it over HTTP.

Do not invent a field, default, enum value, tool name or CLI flag. When this
skill does not say, run `norte --help` or `norte service <command> --help`.

## Resources

| File | Read it for |
| --- | --- |
| `service-json.md` | `service.json`: agents, tools, skills, MCP servers, limits, and the built-in tool names. |
| `providers-models.md` | `providers.json` and `models.json`: wires, auth, quirks, modalities, supported parameters. |
| `cli-json.md` | `cli.json`: the connection, the TUI preferences, lifecycle timings and retention. |

## You are running inside the service you are configuring

The model runs in a session of the same service whose configuration it edits.
A restart kills that session, the turn in flight and every child it spawned.

- **Never run `norte service restart`, `down` or `up` yourself.** Validate the
  change, then ask the user to restart.
- Do not run `norte` or `norte tui` either: they start or attach another client.
- Reading is safe: `norte service config`, `norte service doctor`,
  `norte service status`, `norte service logs`, `norte service catalog`.

## Workspace and which file to edit

`tools.confinement.workspace_only` is `true` by default, so `write`, `edit`,
`read` and `grep` are confined to the service workspace. The user configuration
(`~/.config/norte-code/`) is usually outside it.

- Prefer the project overlay, `<workspace>/.norte-code/service.json`, when the
  change belongs to this project: it is inside the workspace and it wins over
  the user file for every key it sets.
- When the target is outside the workspace (the user `service.json`,
  `providers.json`, `models.json`, `cli.json`, `secrets.json`), do not fight the
  confinement and do not turn it off to make one edit: ask the user to run the
  command or make the edit, and give them the exact JSON or command.
- Arrays in the overlay replace the whole user array, `agents` included. A
  project overlay that lists one agent removes the rest.

## Validation workflow

Follow it in order for every configuration change.

1. **Check the current value.** `norte service config get <path>` prints it, which is the only backup you need: a wrong `set` is refused, and the previous value is in the output.
2. **Edit.** `norte service config set 'PATH=VALUE' [more...]` writes only when the result still loads, and prints the changed lines.
   It creates a missing path, takes several assignments at once (a provider and its model are only valid together), and reads values as JSON, so a string keeps its quotes: `'name="subq"'`. A manual edit works too.
3. **Validate the file on disk.** `norte service config validate [FILE]`
   checks the user `service.json` (or the file given), including keys the
   service would silently ignore. `norte service config` prints the file it
   read and its agents.
4. **Check the running service.** `norte service doctor` checks paths, whether
   `service.json` parses, and whether the service answers. It reads the file on
   disk for the parse check, but the running service still has the old
   configuration in memory: it does not tell you the new settings are loaded.
5. **Ask the user to restart.** There is no reload command. The service reads
   `service.json` and the catalogue at startup.

## Recipes

### 1. Add an OpenAI-compatible provider and model

Edit `providers.json` and `models.json` (outside the workspace: hand the JSON
to the user, or use `norte service providers add`):

```json
{"providers": {"example": {"name": "Example", "environment_keys": ["EXAMPLE_API_KEY"],
  "wires": [{"api": "https://api.example.com/v1", "schema": "openai"}]}}}
```

```json
{"models": [{"id": "vendor/model", "provider_id": "example", "name": "Example model",
  "modalities": {"input": ["text"], "output": ["text"]},
  "limit": {"context": 32768, "output": 4096}, "supported_params": ["tools"]}]}
```

Verify: `norte service catalog` lists the provider and the model, and
`norte service providers get-wires example` shows the wire. Ask for a restart,
then select it with `/models`.

### 2. Make an agent read-only

`norte service config set 'agents.0.tools.disabled=["write","edit","shell"]'`

Verify: `norte service config get agents.0.tools.disabled` returns the three
names and `norte service config validate` passes. `disabled` wins over
`enabled`. A running session keeps its old tool list, so the change is visible
in a new session after the restart.

### 3. Enable the sandbox

`norte service config set 'agents.0.tools.confinement.sandbox.enabled=true'`

Optionally add writable directories with
`norte service config set 'agents.0.tools.confinement.sandbox.writable=["/tmp"]'`.
It uses bubblewrap on Linux and `sandbox-exec` on macOS; a host without them
fails the `shell` call rather than running it unsandboxed.

Verify: `norte service config validate`, then ask for a restart and run a
`shell` call that writes outside the workspace: it must fail.

### 4. Add an MCP server

Inside the workspace, with the overlay or the user file:

```sh
norte service config set 'agents.0.mcpServers.docs.command=npx' \
  'agents.0.mcpServers.docs.args=["-y","@acme/docs-mcp"]' \
  'agents.0.mcpServers.docs.enabled=true'
```

A remote server sets `url` and `headers` instead of `command` and `args`;
exactly one of `command` and `url` is required when the server is enabled.

Verify: `norte service config validate`, ask for a restart, then
`norte service mcps list` shows it and its tools appear as
`mcp__docs__<tool>`.

### 5. Change the default model

`norte service config set 'agents.0.default_provider="subq"' 'agents.0.default_model="subq-savant-latest"'`

One call sets both, because a provider without a model (or the reverse)
fails validation and the write is refused. A path that does not exist yet is
created, so a new entry needs no manual edit first. Values are JSON, so a
string keeps its quotes: `'name="subq"'`. Never split a model id on `/`; the provider is its own key.

Verify: `norte service config validate` and
`norte service config get agents.0.default_model`. Ask for a restart; the
running session keeps its model, and `/models` changes it for one session
without a restart.

### 6. Point the client at a remote service

Edit `cli.json` (outside the workspace):

```json
{"service_url": "https://norte.example.com", "service_auth": "<token>",
 "service_type": "remote"}
```

`service_type: "remote"` makes the CLI refuse to start or stop a local
process. The TUI reads the nested `service.url` and `service.token` when that
object exists, and falls back to the flat keys otherwise; keep both consistent.

Verify: `norte service status` against the new URL, or open the TUI and check
the header shows the remote endpoint. Nothing restarts.

### 7. Restrict one project's agent with the overlay

In `<workspace>/.norte-code/service.json` (inside the workspace):

```json
{"agents": [{"name": "norte-code", "tools": {"disabled": ["shell"]}}]}
```

The overlay merges key by key and arrays replace the user value, so this file
replaces the whole user `agents` array: list every agent the project needs.

Verify: `norte service config` prints the merged result (it shows the user
file, so use `norte service doctor` for the parse check of the merged file) and
`norte service config validate <workspace>/.norte-code/service.json` checks the
overlay itself.

### 8. Allow plugin-injected messages for one plugin

`norte service config set 'agents.0.plugins.browser.allow_user_messages=true'`

Both switches must be on: this per-plugin one and
`tools.plugin_messages.enabled` (true by default).

Verify: `norte service config validate`, ask for a restart, and check the
plugin's messages appear in a new session.

## Skills, secrets and runtime files

- Skills are directories with a `SKILL.md` (YAML frontmatter `name`,
  `description`, optional `license`, `compatibility`, `metadata`,
  `allowed-tools`). Discovery roots: the executable's `assets/skills`, the user
  `skills/`, `~/.agents/skills` when `interop` is on, each `skills.paths` entry,
  `<workspace>/.norte-code/skills`, `<workspace>/.agents/skills`.
- This bundled skill is installed under the user `skills/norte-code/` with a
  `.norte-code-managed` marker. Its files are refreshed on upgrade while they
  are unmodified, and a file you edit is kept. `norte_code_skill: false` in
  `cli.json` removes it.
- `secrets.json` is a flat object of provider id to key, written with mode 0600.
  Key precedence: `environment_keys` in order, the host cache, the OS keyring,
  then `secrets.json`. Never print a key, and never write one into a URL,
  headers, `environment_keys` or an answer.
- Runtime: `server.pid` and `server.log` in the state directory, `sessions.db`
  and the replay log in the data directory. `NORTE_CODE_DATABASE` and
  `NORTE_CODE_PLUGINS` override paths; `NORTE_CODE_BIND` sets the address.

## Built-in slash commands

`/plugin`, `/host`, `/clear-data`, `/theme`, `/diff`, `/rail`, `/tool-verbosity`,
`/tool-grouping`, `/tool-output-expand`, `/charts-density`, `/charts-contrast`,
`/charts-dot-size`, `/plans`, `/artifacts`, `/agent`, `/compact`, `/new`,
`/models`, `/open`, `/reasoning`, `/queue`, `/debug`.

These names are reserved: a plugin that registers one is refused.
