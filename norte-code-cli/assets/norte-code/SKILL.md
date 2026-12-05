---
name: norte-code
description: Use and configure Norte Code. Covers the CLI and TUI entry points, service.json and agents, the provider and model catalogue, cli.json, built-in tools, slash commands, skills, secrets and runtime files.
---

# Norte Code

Norte Code is a terminal coding agent. A background service owns sessions,
configuration, the provider catalogue and tool execution; the `norte` CLI and
the TUI are clients that attach to it over HTTP.

Do not invent a field, default, enum value, tool name or CLI flag. When this
skill does not say, run `norte --help` or `norte service <command> --help`.

## CLI entry points

| Command | What it does |
| --- | --- |
| `norte` | Restart the local service in the current directory when no other TUI is open, then open the TUI. The last TUI normally stops the local service on exit. |
| `norte tui` | Run only the terminal interface and attach without restarting the service. |
| `norte service up` | Start the service detached. |
| `norte service down` | Stop the running service. |
| `norte service restart` | `down` then `up`. |
| `norte service status` | Print whether the service is running and where its files are. |
| `norte service logs` | Print the service log. Flags: `-f`/`--follow` (alias `--live`), `-n`/`--lines` (default 200). |
| `norte service doctor` | Check paths, files and whether the service answers. |
| `norte service config` | Print the resolved service configuration. |
| `norte service catalog` | Print the provider and model catalogue (same as `providers list`). |
| `norte service providers [COMMAND]` | `list` (default), `add <ID> [--name N] [--keys a,b]`, `add-wire <ID> --schema S[,S] [--base-url URL] [--auth KIND]`, `remove-wire <ID> --schema S[,S]`, `get-wires <ID>`, `remove <ID>`. |
| `norte service mcps [COMMAND]` | `list [--agent A]` (default), `add <NAME> [--command C] [--arg A]... [--env K=V]... [--url U] [--header K=V]... [--allow T]... [--deny T]... [--agent A] [--disabled]`, `remove <NAME> [--agent A]`. |
| `norte service plugins [COMMAND]` | `list` (default), `add <URL> [--package P] [--all]`, `remove <NAME>`, `enable <NAME>`, `disable <NAME>`. |
| `norte service telemetry [COMMAND]` | `overview [--window hour\|day\|week\|month\|all] [--recent N] [--json]` (default: `overview --window all`). Needs a running service. |

`norte service serve` exists but is hidden: it runs the RAEP server in the
current process.

Use `norte service status`, `logs` and `doctor` before inspecting runtime files
by hand. Configuration changes to `service.json` or the catalogue need a
service restart or reload; `cli.json` is read when the client starts.

## File locations

| Path | Contents |
| --- | --- |
| `$XDG_CONFIG_HOME/norte-code/`, else `~/.config/norte-code/` (else `%APPDATA%\norte-code\` on Windows) | `service.json`, `cli.json`, `providers.json`, `models.json`, `secrets.json`, `skills/`, `plugins/` |
| `<workspace>/.norte-code/service.json` | Project overlay, merged over the user `service.json` |
| `<workspace>/.norte-code/cli.json` | Project client overlay, read by the CLI but not by the TUI |
| `$XDG_STATE_HOME/norte-code/`, else `~/.local/state/norte-code/` | `server.pid`, `server.log` |
| `$XDG_DATA_HOME/norte-code/`, else `~/.local/share/norte-code/` (else `%APPDATA%`) | `sessions.db` and the replay log, upload index and pin migration output beside it |
| `~/.config/norte-code/plugins/` | Installed plugins; `NORTE_CODE_PLUGINS` overrides the directory |

Environment overrides: `NORTE_CODE_DATABASE` (session database path),
`NORTE_CODE_PLUGINS` (plugin directory), `NORTE_CODE_BIND` (listen address,
default `127.0.0.1:8787`), `NORTE_CODE_AUTH_TOKEN` (service bearer token),
`NORTE_CODE_TOKIO_WORKERS`, `NORTE_CODE_REPLAY_CAPACITY`,
`NORTE_CODE_MAX_CONNECTIONS`. `XDG_CONFIG_HOME`, `XDG_STATE_HOME`,
`XDG_DATA_HOME` and `HOME` decide the rest.

The service merges the user file and then the project overlay deeply: JSON
objects merge key by key, arrays and scalars replace the user value. A project
overlay array therefore replaces the whole global array, `agents` included.

A key the schema does not define is a parse error, and so is a wrong type. Most
numeric fields are range-checked when the file loads, and the service refuses to
start with an invalid file: its message names the key and the reason, for
example `tools.shell_limits.max_timeout_ms: must be between 1 and 86400000
milliseconds`, or a complaint that an MCP server needs either a command or a
URL. Run
`norte service config` to print the merged result and `norte service doctor` to
see whether it loads.

## service.json

Top level:

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `version` | integer | `1` | Must be `1`; anything else stops startup. |
| `default_agent` | string | `"norte-code"` | Must name an entry in `agents`. |
| `agents` | array of agent objects | one default agent | Must be nonempty when present; names must be unique. |
| `raep_limits` | object | see below | Service-wide capacity, outside `agents`. |

When `agents` is absent the loader accepts a single-agent object at the root:
its `name` becomes `default_agent` and `raep_limits` is still service-wide.
Every field is optional unless stated.

### Agent fields

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `version` | integer | `1` | Must be `1`. |
| `name` | nonempty string | `"norte-code"` | Unique identifier used by RAEP attachment. |
| `description`, `origin_url`, `author` | string or null | `null` | Metadata. |
| `default_provider`, `default_model` | string or null | `null` | Set both or neither; must name an existing provider and model. Never split a model id on `/`. |
| `delegates` | array of agent names | `[]` | Profiles this agent may spawn. Empty disables delegation. |
| `default_subagent_delegation` | string or null | `null` | Default child profile; must also appear in `delegates`. Alias in older files: `subagent`. |
| `system_prompt` | string or null | `null` | Replaces the base prompt. |
| `compaction` | object | see below | |
| `retry` | object | see below | |
| `provider_http` | object | see below | |
| `delegation` | object | see below | |
| `mcp_limits` | object | see below | |
| `reasoning` | object | `{"default":"auto"}` | `default` is `auto`, `off`, an effort name, or `{"budget": N}`; checked against the model. |
| `approvals` | object | `{"allow":[],"deny":[]}` | Tool-wide rules that outlive a session; deny wins over allow. |
| `max_iterations` | integer >= 1 or null | `null` | Model iterations per turn; null is unlimited. |
| `extensions` | object | `{}` | Vendor request fields keyed `<wire-family>:<dotted.path>`, for example `openai.chat:provider`. |
| `cost` | object | `{"show":true}` | `show`: boolean. |
| `tools` | object | see below | |
| `plugins` | object | `{}` | `{ "<plugin-id>": { "allow_user_messages": false } }`. |
| `skills` | object | see below | |
| `mcpServers` | object | `{}` | MCP servers by name; each name may hold letters, digits, `-`, `_`, and not `__`. |

`ui` is not a `service.json` field: the agent's own `ui` block is ignored by the
service, and the CLI reads the interface preferences from `cli.json`.

### Nested agent blocks

`compaction`: `enabled` (bool, `true`), `threshold` (number in `(0,1]`, `0.90`),
`trigger` (`"idle"` or `"eager"`, `"idle"`), `keep_recent` (integer >= 1, `6`).

`retry`: `max_attempts` (integer `0..=10`, `4`; `0` disables), `max_delay_ms`
(integer `0..=600000`, `60000`), `backoff_ms` (integer `0..=600000`, `5000`).
Only rate limits, overload, server errors and transport errors are retried.

`provider_http`: `connect_max_retries` (`0..=10`, `4`), `connect_timeout_ms`
(`1..=60000`, `10000`), `request_timeout_ms` (`1..=3600000`, `120000`, not
shorter than `connect_timeout_ms`), `stream_idle_timeout_ms` (`1..=3600000`,
`300000`).

`delegation`: `max_depth` (`1..=8`, `3`), `max_concurrent` (`1..=64`, `3`),
`max_held_messages` (`1..=1000`, `20`), `child_idle_ttl_s` (`60..=31536000`,
`172800`; idle children are archived, keeping their history).

`mcp_limits`: `request_timeout_ms` (`1000..=600000`, `60000`) for every
handshake, listing and call.

`raep_limits` (service-wide, each integer `> 0` unless noted): `replay_capacity`
`2000`, `replay_bytes` `8388608`, `max_concurrent_jobs` `8`,
`job_output_retention_s` `86400`, `idempotency_capacity` `4096`,
`max_queued_inputs` `8`, `max_frame_bytes` `1048576`, `max_artifact_bytes`
`16777216`, `max_export_bytes` `67108864`, `export_ttl_s` `3600`,
`max_connections` `64`, `command_timeout_ms` (`1..=600000`) `120000`.

### tools

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `enabled` | array of strings | `[]` | Exact callable tool names. Empty keeps every otherwise available tool. |
| `disabled` | array of strings | `[]` | Tools never registered. Always wins over `enabled`. |
| `auto_turn_on_job_end` | boolean | `false` | Start a turn when a detached job ends and the session is idle. |
| `command_max_model_bytes` | integer `1024..=1048576` | `131072` | Bytes of each `shell` stream that reach the model. |
| `verbose_tool_output_chars` | integer `1..=100000` | `4000` | Longest tool output the verbose renderer shows. |
| `read_limits.max_file_bytes` | integer `> 0` | `16777216` | |
| `read_limits.max_output_bytes` | integer `> 0` | `65536` | Not above `max_file_bytes`. |
| `read_limits.max_lines` | integer `> 0` | `2000` | |
| `read_limits.max_matches` | integer `> 0` | `200` | |
| `read_limits.max_line_width` | integer `> 0` | `500` | |
| `shell_limits.allow_indefinite` | boolean | `true` | Whether `timeout_ms: 0` runs unbounded. |
| `shell_limits.default_timeout_ms` | integer `1..=86400000` | `120000` | |
| `shell_limits.max_timeout_ms` | integer `1..=86400000` | `600000` | Larger requests are clamped. |
| `confinement.workspace_only` | boolean | `true` | Confine tool paths to the workspace. |
| `confinement.sandbox.enabled` | boolean | `false` | bubblewrap on Linux, `sandbox-exec` on macOS. |
| `confinement.sandbox.network` | boolean | `false` | |
| `confinement.sandbox.writable` | array of paths | `[]` | Extra writable directories; no empty paths. |
| `plugin_messages.enabled` | boolean | `false` | Allow plugin-injected user messages. |
| `plugin_messages.max_messages_per_turn` | integer >= 0 | `2` | |
| `plugin_messages.max_bytes` | integer >= 0 | `1048576` | |
| `plugin_messages.allow_media` | boolean | `false` | |

Precedence: with `enabled` empty or absent every otherwise available tool is
eligible; a nonempty `enabled` allows only those exact names; `disabled`
removes a tool regardless.

```json
{"tools": {"enabled": ["read"], "disabled": ["read"]}}
```

That exposes nothing. Names are the ones the model calls: built-in names,
`mcp__<server>__<tool>` for MCP tools, and the declared name for plugin tools.
The lists are captured at session creation, survive restarts and forks, and a
delegated session inherits its parent's restrictions (allowlists intersect,
deny lists combine). Tool approval rules cannot bring back a filtered tool.
Use a new session to test a change.

### skills

`enabled` (bool, `true`), `paths` (array, `[]`; extra roots after the user
root), `interop` (bool, `true`; also read `.agents/skills`), `allow_scripts`
(bool, `false`; registers `skill_script`, which is not sandboxed),
`honor_allowed_tools` (bool, `false`; parsed but not enforced, it grants
nothing), `max_skills` (integer >= 1, `128`), and `limits`:
`max_skill_file_bytes` `1048576`, `max_body_bytes` `65536`,
`default_resource_bytes` `262144`, `recommended_lines` `500`,
`max_shebang_bytes` `4096`, `max_script_output_bytes` `1048576`,
`max_script_model_bytes` `32768`, `default_script_timeout_ms` `120000`,
`max_script_timeout_ms` `600000`.

### mcpServers

Each entry is local (`command`, `args`, `env`) or remote (`url`, `headers`);
exactly one of `command` and `url` is set for an enabled server, and the service
rejects a name with both or with neither. Fields:
`command` (string, `""`), `url` (string or null, `null`), `args` (array, `[]`),
`env` (object, `{}`), `headers` (object, `{}`), `enabled` (bool, `true`),
`allow` (array, `[]`; empty means every tool), `deny` (array, `[]`; wins over
`allow`). `allow` and `deny` use the server's own tool names, without the
`mcp__<server>__` prefix. A local child gets only `env` and `PATH`.

## providers.json

`providers` is a map keyed by provider id.

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `name` | string | `""` | Display name; falls back to the provider id. |
| `doc` | string or null | `null` | Documentation URL. |
| `environment_keys` | array of strings | `[]` | Environment variables that may hold the key, tried in order. Never put a key here. |
| `wires` | array of wire objects | `[]` | |

A wire rejects unknown fields. `api` (string, required) is the full base URL and
must be HTTP or HTTPS with a host and no embedded credentials. `schema` is
required: `openai` (chat completions), `anthropic` (Messages), `google`
(`generateContent`) or `responses` (OpenAI Responses). `auth` is optional:
`bearer` (`Authorization: Bearer`), `x_api_key` (`x-api-key`), `x_goog_api_key`
(`x-goog-api-key`) or `disabled`. When absent the schema decides: `bearer` for
`openai` and `responses`, `x_api_key` for `anthropic`, `x_goog_api_key` for
`google`. `headers` (object, `{}`) adds static headers. `quirks` (array, `[]`)
takes `no_stream_usage`, `no_prompt_cache_key` or `no_prompt_cache_breakpoints`,
restricted per wire: `openai` accepts `no_stream_usage` and
`no_prompt_cache_key`; `responses` accepts `no_prompt_cache_key` and
`no_prompt_cache_breakpoints`; `anthropic` accepts `no_prompt_cache_breakpoints`;
`google` accepts none.

A provider may list each schema only once. When several wires exist and none is
named, the order is `openai`, `anthropic`, `google`, `responses`.

```json
{"providers": {"example": {"name": "Example", "environment_keys": ["EXAMPLE_API_KEY"],
  "wires": [{"api": "https://api.example.com/v1", "schema": "openai"}]}}}
```

## models.json

`models` is an array; a model is identified by the pair (`id`, `provider_id`).

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `id` | string, required | - | The id the provider expects; may contain slashes. |
| `provider_id` | string, required | - | A key of `providers`. |
| `canonical_slug` | string | `""` | Falls back to `<provider_id>/<id>`. |
| `name` | string | `""` | Falls back to `id`. |
| `description`, `family`, `knowledge`, `release_date`, `last_updated` | string or null | `null` | |
| `open_weights` | boolean | `false` | |
| `modalities.input`, `modalities.output` | array | `[]` | `text`, `image`, `audio`, `video`, `document` (a PDF is `document`). |
| `limit.context` | integer or null | `null` | Above 100000000 is dropped with a warning; `0` becomes null. |
| `limit.output` | integer or null | `null` | Above 10000000 is dropped with a warning. |
| `status` | `deprecated`, `beta` or absent | absent | |
| `supported_params` | array | `[]` | Closed set, see below. |
| `supported_params_complete` | boolean | `false` | Set only for an authoritative list. |
| `quirks` | object keyed by wire schema | `{}` | Adds to that wire's quirks; the provider must serve that wire. |
| `pricing.input`, `pricing.output`, `pricing.cached` | number or null | `null` | USD per token, reference only, never a cost source. |
| `reasoning.mandatory` | boolean | `false` | The model always reasons. |
| `reasoning.default_enabled` | boolean | `false` | |
| `reasoning.default_effort` | effort or null | `null` | |
| `reasoning.supported_efforts` | array | `[]` | `none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`. |
| `reasoning.budget_supported` | boolean | `false` | Alias on read: `supports_budget`. |

`supported_params` values (unknown names fail parsing): `temperature`, `top_p`,
`top_k`, `min_p`, `top_a`, `frequency_penalty`, `presence_penalty`,
`repetition_penalty`, `logit_bias`, `max_output_tokens` (alias `max_tokens`),
`stop_sequences` (alias `stop`), `seed`, `tools`, `tool_choice`, `logprobs`,
`top_logprobs`, `reasoning`, `reasoning_effort`, `include_reasoning`,
`response_format`, `structured_output`, `verbosity`.

The catalogue file is capped at 32 MiB. It must define at least one provider
and one model, every model must name a configured provider, and each model
identity must be unique.

```json
{"models": [{"id": "vendor/model", "provider_id": "example", "name": "Example model",
  "modalities": {"input": ["text"], "output": ["text"]},
  "limit": {"context": 32768, "output": 4096}, "supported_params": ["tools"]}]}
```

Capabilities, limits and pricing of a real model are provider facts: look them
up rather than copying an example.

## cli.json

Read by the CLI and the TUI from `$XDG_CONFIG_HOME/norte-code/cli.json`.
The TUI does not load the project overlay.

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `service_url` | string | `"http://127.0.0.1:8787"` | Flat service endpoint used by the CLI. |
| `service_auth` | string or null | `null` | Flat bearer token. |
| `service_type` | `"local"` or `"remote"` | `"local"` | Remote rejects start, stop and restart. |
| `agent_id` | string | `"norte-code"` | Agent named at attachment. |
| `norte_code_skill` | boolean | `true` | Install the managed skill at startup; `false` removes it. |
| `verbosity` | `"low"`, `"medium"`, `"high"` | `"medium"` | Legacy CLI display setting. |
| `queue_mode` | `"reject"`, `"queue"`, `"interrupt"` | `"queue"` | What a mid-turn message does. |
| `diff_style` | `"unified"`, `"split"` | `"unified"` | Edit diff layout. |
| `charts.contrast` | integer `0..=100` | `75` | Top-level chart ramp; distinct from `ui.chart_*`. |
| `charts.density` | integer `0..=100` | `82` | |
| `charts.dot_size` | `"small"`, `"medium"`, `"large"` | `"medium"` | |
| `service.url` | string | required if `service` exists | Nested TUI connection URL. |
| `service.token` | string or null | `null` | Nested TUI bearer token. |
| `ui` | object | see below | TUI preferences. |
| `service_lifecycle` | object | see below | Local process timings. |
| `reconnect` | object | see below | Event stream backoff. |
| `retention` | object | see below | In-memory history limits. |

Connection shapes: the TUI uses `service.url` and `service.token` when the
`service` object exists, otherwise it falls back to `service_url` and
`service_auth`. CLI lifecycle commands always use the flat `service_*` keys.
Keep both consistent when editing.

`service_lifecycle`: `tokio_workers` (`1..=1024`, `4`; `NORTE_CODE_TOKIO_WORKERS`
wins), `startup_wait_ms` (`60000`), `startup_poll_ms` (`150`),
`stop_wait_ms` (`10000`), `stop_poll_ms` (`100`), `kill_settle_ms`
(`0..=10000`, `200`).

`reconnect`: `retry_base_ms` (`1..=60000`, `400`), `retry_max_ms`
(`1..=3600000`, `5000`), `give_up_attempts` (`1..=20`, `3`),
`healthy_stream_s` (`1..=3600`, `10`).

`retention`: `transcript_max_items` (`1000`), `transcript_keep_items` (`800`),
`console_max_lines` (`500`), `console_keep_lines` (`400`).

### ui (TUI only)

| Key | Type and default | Effect |
| --- | --- | --- |
| `theme` | string or null | Active theme name. Built-ins: `dark` (default), `bye_retina`, `bone`, `amoled`. |
| `themes` | array | Custom themes: `name`, optional `base` (default `dark`), optional `palette` of `#RRGGBB` overrides (`background`, `foreground`, `primary`, `secondary`, `muted`, `accent`, `destructive`, `success`, `warning`, `border`, `ring`, `border_set`). |
| `rail_position` | `left` (default), `right`, `top`, `bottom`, `hide` | Session rail position. |
| `debug` | boolean, `false` | Performance overlay. |
| `show_tool_output` | boolean, `false` | Expand tool results by default. |
| `tool_verbosity` | boolean, `false` | Group reasoning and tool activity into expandable blocks. |
| `chart_density` | integer `2..=6`, `4` | Chart glyph density. |
| `chart_contrast` | number `0.25..=4.0`, `1.0` | Chart glyph contrast. |
| `chart_dot_size` | `small`, `medium` (default), `large` | Halftone dot size. |
| `reasoning` | `auto`, `low`, `medium`, `high` | Default reasoning level. |
| `send_mode` | `steer`, `queue`, `interrupt`, `reject` | Behavior when sending during a turn. |
| `diff_mode` | `unified`, `split` | Edit diff layout. |

The TUI writes preference changes back into `ui` and preserves the other keys.

## Built-in tools

The service registers these. The callable name is what `tools.enabled` and
`tools.disabled` match.

| Name | Purpose and parameters |
| --- | --- |
| `read` | Read a text file with paging, or attach an image. Parameters: `path`, `lines` (`{start,end}`), `tail`, `pattern`, `context`, `invert`, `ignore_case`, `count_only`, `max_matches`; bounded by `tools.read_limits`. |
| `write` | Create or replace a whole file: `path`, `content`. |
| `edit` | Apply search-and-replace edits: `path` plus `edits` (each `old`, `new`, optional `occurrence`) or `old_string`/`new_string`; each search must match exactly once unless an occurrence is given. |
| `shell` | Run a script in the workspace: `script`, `shell` (default `sh`), `cwd`, `env`, `timeout_ms` (0 means unbounded when `allow_indefinite`), `detach`, `max_output_bytes`, `stdin`, `stdin_blob`, `merge_stderr`, `summary_patterns`, `summary_lines`; bounded by `shell_limits` and `command_max_model_bytes`. |
| `grep` | Search files line by line with a regular expression, honoring `.gitignore` and skipping binaries; returns `path:line: text`. Parameters: `pattern`, `path`, `glob`, `ignore_case`, `max_matches`, `offset`. |
| `todo` | Replace the session's visible task checklist: the full list with a status per item. |
| `plan` | Manage durable Markdown plans: `propose`, `list`, `get`, `set_status` (pending or canceled), `delete`. |
| `spawn_agent` | Create a child session and run `task` as its first turn: `task`, optional `title`, `agent_id`, `detach`, `output_schema`. Bounded by `delegation.max_depth`. |
| `inspect_agent` | Inspect a child: `view` = `status` (default), `transcript`, `events`, `jobs`; `limit`, `head`, `tail`, `from_seq`. |
| `message_agent` | Send to a child: `content`, `delivery` = `steer` (default), `queue`, `interrupt`, optional `reply_to_question_id`. |
| `list_agents` | List children and their states plus the profiles this session may spawn: optional `limit` (`1..=100`), `state` (1 to 5 states). |
| `wait_agent` | Wait for a child: optional `until` (`finished`), `timeout_s` (`0..=600`, default 300). |
| `stop_agent` | Stop a child: `mode` = `graceful` (default) or `kill`, optional `timeout_s` (`1..=600`, default 30), `reason`. |
| `delete_agent` | Delete a stopped child with its conversation, plans and artifacts, and its own children. |
| `ask_delegator` | Ask the parent for information or a decision: `question` (up to 4096 characters), optional `options` (up to 8). |
| `manage_jobs` | Background jobs of this session: `action` = `list`, `check` with `id`, or `stop` with `id`. |
| `skill` | With `skills.enabled`: `list` installed skills or `activate` one by exact name. |
| `skill_resource` | Read a file bundled with an activated skill, by path relative to its root. |
| `skill_script` | Only with `skills.allow_scripts`: run a script bundled with an activated skill, with separate argv entries. |

MCP tools join the same registry as `mcp__<server>__<tool>`.

Every built-in name, as a list to copy into `tools.enabled` or `tools.disabled`:

```
read write edit shell grep todo plan manage_jobs
spawn_agent inspect_agent message_agent list_agents wait_agent stop_agent delete_agent ask_delegator
skill skill_resource skill_script
```

`skill_script` appears only when `skills.allow_scripts` is true; the three
`skill*` tools appear only when `skills.enabled` is true. The delegation tools
are always registered, and `spawn_agent` is refused when the agent has no
`delegates` or the session already sits at `delegation.max_depth`.

### Plugin tools

Plugins can also supply tools. They are declared by the plugin and registered
on the host side into the same registry, so the model sees one list and a call
follows the same approval path. The plugin owns their names and behavior:
they are not built-ins, they do not appear in the table above, and they are
not documented here. Plugin-contributed catalogue entries are owned by the
plugin too, and a provider or model a plugin adds is not in `providers.json` or
`models.json`. Installed plugins live in `~/.config/norte-code/plugins` (or
`NORTE_CODE_PLUGINS`), with `sources.json` recording where each was installed
from; `norte service plugins list` shows them. Inspect a plugin's own files for
what it provides.

## Built-in slash commands

These names are built in, in listing order: `/plugin`, `/host`, `/clear-data`, `/theme`, `/diff`, `/rail`,
`/tool-verbosity`, `/tool-grouping`, `/tool-output-expand`, `/charts-density`,
`/charts-contrast`, `/charts-dot-size`, `/plans`, `/artifacts`, `/agent`,
`/compact`, `/new`, `/models`, `/open`, `/reasoning`, `/queue`, `/debug`.

These names are reserved for the interface: a plugin that tries to register one
is refused, so plugins cannot shadow a built-in command.

## Skills

Skills are directories, each containing a `SKILL.md` with YAML frontmatter
(`name`, `description`, optional `license`, `compatibility`, `metadata`,
`allowed-tools`) followed by Markdown. Discovery roots, in order: the
executable's `assets/skills`, `$XDG_CONFIG_HOME/norte-code/skills` (else
`~/.config/norte-code/skills`), `~/.agents/skills` when `interop` is on, each
configured `skills.paths` entry, `<workspace>/.norte-code/skills`, and
`<workspace>/.agents/skills` when `interop` is on.

The CLI installs this bundled operations skill into the user
`skills/norte-code/` directory with a `.norte-code-managed` marker. It writes
`SKILL.md` only when the directory is new, or when the marker exists and the
file is missing; it never overwrites a customized copy. With
`norte_code_skill: false` it removes `SKILL.md`, the marker and the directory
when the marker is present, and leaves a directory it does not manage alone.

## Secrets

`secrets.json` sits beside `service.json` in the user configuration directory
and is a flat object of provider id to key. It is written atomically with mode
0600 and never holds a project key.

Key precedence: the provider's `environment_keys`, in order (first set and
non-blank variable wins), then the host's cache, the OS keyring, and
`secrets.json`. Select a model
through `/model` or `/models` to be prompted for a missing key; the prompt is
masked and the value is saved to the store. Keys are held in a redacted type
and never enter a model event, a log or a child process.

Never print a secret value, and never write one into `environment_keys`, a URL,
headers or an answer. To check what a provider has, print the variable name or
the `ProviderKeySource` (`not_needed`, `environment`, `file`, `keyring`,
`missing`, `unknown`), not the value.

## Runtime files and workspace

`server.pid` and `server.log` live in the state directory; the session database
is `sessions.db` in the data directory, with the replay log, upload index and
pin migration output beside it.

The service workspace is the working directory where the service process
starts. `norte` restarts the local service in the current directory when no
other TUI is open; otherwise it attaches to the running service, which keeps
its workspace, and `norte tui` never changes it. A remote service runs in its
own directory: a client's current directory is not sent as a workspace. The
service loads `AGENTS.md` from its workspace root as project instructions and
reads `<workspace>/.norte-code/service.json` as the project overlay.

Preserve unrelated settings when editing configuration, validate JSON before
saving, and restart or reload the service after changing `service.json` or the
catalogue.
