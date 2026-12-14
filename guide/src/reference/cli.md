# CLI

The binary is `norte`. It manages the daemon and runs noninteractive prompts.
The daemon owns sessions, execution and plugins. The CLI connects over RAEP 2
HTTP/SSE. The previous TUI and its subcommand are outside this candidate.

```text
norte [OPTIONS] [COMMAND]
```

## Headless prompts

| Option | Meaning |
| --- | --- |
| `-p`, `--prompt PROMPT` | Run one prompt; use `-p -` to read it from stdin. |
| `--persists` | Explicitly allow a new durable session. Its ID is printed to stderr. |
| `--session-id SESSION` | Target an existing session instead of creating one. |
| `--timeout SECONDS` | Bound the time without an event: 1 to 3600 seconds, default 300. |
| `--agent AGENT` | Select the agent for a new session, or assert it matches an existing one. |

The current daemon/CLI path returns a settled text answer. It rejects unsupported
prompt modes and overrides before submission rather than accepting them silently.

```sh
norte --persists --prompt "Summarize this crate" --timeout 60
```

## Subcommands

### `norte operations`

Prints compatible read-only session operation descriptors as JSON. Discovery
does not grant access to a particular session.

### `norte read-operation --name NAME --version VERSION --session-id SESSION`

Reads one JSON object from stdin (up to 16 KiB) and prints the result as JSON.
Uses the exact contract advertised by discovery, not a client-side table of
plugin names. It never acquires control or invokes a mutating contract.

### `norte service up`

Starts the service detached. Prints the PID and the log path; if the
service is already up it says so and does nothing.

### `norte service down`

Stops the running service with `SIGTERM` and waits for it to exit.

### `norte service restart`

`down` followed by `up`.

### `norte service status`

Prints the endpoint, PID, liveness, readiness, default agent, number of
agents loaded, replay state, and the pidfile and log paths, with colour.

### `norte service catalog`

Prints the providers and models the host knows, grouped by provider, with
colour.

### `norte service config`

Prints the service configuration — agents (delegates, model, provider,
reasoning, approvals, skills, MCP servers), plus the client configuration
(service URL, agent id, verbosity).

### `norte service logs`

Prints the service log. With `--live` (or `-f`/`--follow`) it follows new
lines until interrupted.

### `norte service doctor`

Checks paths, files, the service and the pidfile, and prints a summary
(`N ok · M warn · K fail`) with the recommended next step.

### `norte service plugins …`

Manage plugins installed on this machine (a git repository is cloned, built
as a cdylib and copied into the plugin directory).

| Form | Meaning |
| --- | --- |
| `plugins list` | Show installed plugins, enabled/disabled, and their recorded source. |
| `plugins add <URL> [--package NAME] [--all]` | Install from a git repository. With no `--package`, every plugin package the workspace can build is installed. |
| `plugins remove <NAME>` | Remove an installed plugin. |
| `plugins disable <NAME>` | Disable a plugin (rename to `.disabled`). |
| `plugins enable <NAME>` | Re-enable a disabled plugin. |

Plugins are loaded when the service starts, so restart it (`norte service
restart`) after installing, updating, removing, enabling or disabling.

### `norte service providers …`

Edit `providers.json` (who serves models, and over which wires).

| Form | Meaning |
| --- | --- |
| `providers list` | Show providers — the catalogue files and any a plugin injected. |
| `providers add <ID> [--name DISPLAY] [--keys KEY1,KEY2,…]` | Add or replace a provider record; `--keys` is a comma-separated list of environment variables the key comes from. Wires are managed separately below. |
| `providers add-wire <ID> --schema SCHEMA [--base-url URL] [--auth AUTH]` | Add (or replace) a wire. `--schema` is `openai`, `anthropic` or `google`; `--auth` is `bearer`, `x_api_key`, `x_goog_api_key` or `disabled` (default: the schema's own header). |
| `providers remove-wire <ID> --schema SCHEMA[,SCHEMA…]` | Remove one or more wires. |
| `providers get-wires <ID>` | Show the wires of a provider. |
| `providers remove <ID>` | Remove a provider and every model that names it. |

When the service is running, the catalogue is refreshed in place; otherwise
the files are written and picked up on the next start.

Key resolution is environment first, then `secrets.json` beside the config
(mode 0600). Model execution checks both; if the provider's key
is missing, it opens a prompt to paste it and saves it under the provider id.
Press Ctrl+D on a model or provider to erase its saved key after a
confirmation; Ctrl+Delete also works when the terminal reports it. An
environment variable is reported, never removed.

### `norte service mcps …`

Edit the MCP servers in `service.json`.

| Form | Meaning |
| --- | --- |
| `mcps list [--agent NAME]` | Show configured servers, plus the live view when the service is up. |
| `mcps add <NAME> --command CMD [--arg A] [--env K=V] [--allow T] [--deny T] [--agent NAME] [--disabled]` | Add a local (stdio) server. |
| `mcps add <NAME> --url URL [--header K=V] …` | Add a remote (Streamable HTTP) server. |
| `mcps remove <NAME> [--agent NAME]` | Remove a server. |

MCP servers are connected when the service starts, so restart it
(`norte service restart`) after adding or removing.

## Chat commands

A session reads commands from the same line editor. Anything that starts with
`/` is a command; anything else is a message. The editor completes names and
arguments in dimmed text, and Tab accepts.

| Command | Meaning |
| --- | --- |
| `/new [PROVIDER MODEL]` | Start a new session, optionally on a model. |
| `/open SESSION` | Open a saved session by id. |
| `/models [PROVIDER/MODEL]` | Open the model picker, or select one. |
| `/models delete PROVIDER` | Delete a saved provider key, after confirming. |
| `/reasoning [auto\|off\|EFFORT\|budget TOKENS]` | Set the reasoning mode for the session. |
| `/queue [MODE]` | Set what a message typed mid-turn does: `steer`, `queue`, `interrupt` or `reject`. |
| `/compact [set KEY VALUE]` | Compact now, or change `enabled`, `threshold`, `trigger` or `keep_recent`. |
| `/agent [approve\|deny\|forget TOOL]` | Open the agent overlay, or edit one approval rule (`--agent=NAME` targets another profile). |
| `/agent mcp [SERVER [enable\|disable]]` | List, toggle or edit one MCP server. |
| `/artifacts` | Open the session's artifacts. |
| `/plugin ...` | Plugin commands, same as `norte service plugins`. |
| `/host`, `/clear-data` | Show the host details, or erase operational data. |
| `/theme`, `/diff`, `/rail` | Change the theme, the diff layout or the rail position. |
| `/tool-verbosity`, `/tool-grouping`, `/tool-output-expand` | Tool display toggles. |
| `/charts-density`, `/charts-contrast`, `/charts-dot-size` | Chart display settings. |
| `/debug` | Performance overlay. |

## Exit status

`0` success, `1` failed turn, `2` usage or configuration error.
