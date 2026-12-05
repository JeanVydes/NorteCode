# service.json

`$XDG_CONFIG_HOME/norte-code/service.json`, else `~/.config/norte-code/service.json`,
merged with the project overlay `<workspace>/.norte-code/service.json`. The
service reads it at startup. Edit it with `norte service config get|set|validate`
when you can, so an invalid value is refused before it is written.

## Envelope

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `version` | integer | `1` | Must be `1`; anything else stops startup. |
| `default_agent` | string | `"norte-code"` | Must name an entry in `agents`. |
| `agents` | array of agent objects | one default agent | Nonempty when present; names unique. |
| `raep_limits` | object | see below | Service-wide capacity, outside `agents`. |

When `agents` is absent the loader accepts a single agent object at the root:
its `name` becomes `default_agent`, and `raep_limits` is still service-wide.
Every field is optional unless stated.

Unknown keys are ignored by the loader, which is why
`norte service config validate` reports them: a typo would otherwise change
nothing silently.

## Agent fields

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `version` | integer | `1` | Must be `1`. |
| `name` | nonempty string | `"norte-code"` | Unique; used by RAEP attachment. |
| `description`, `origin_url`, `author` | string or null | `null` | Metadata. |
| `default_provider`, `default_model` | string or null | `null` | Set both or neither; must name an existing provider and model. Never split a model id on `/`. |
| `delegates` | array of agent names | `[]` | Profiles this agent may spawn. Empty disables delegation. |
| `default_subagent_delegation` | string or null | `null` | Default child profile; must also appear in `delegates`. |
| `system_prompt` | string or null | `null` | Replaces the base prompt. |
| `compaction` | object | see below | |
| `retry` | object | see below | |
| `provider_http` | object | see below | |
| `delegation` | object | see below | |
| `mcp_limits` | object | see below | |
| `reasoning` | object | `{"default":"auto"}` | `default` is `auto`, `off`, an effort name, or `{"budget": N}`; checked against the model. |
| `approvals` | object | `{"allow":[],"deny":[]}` | Tool-wide rules that outlive a session; deny wins over allow. |
| `max_iterations` | integer >= 1 or null | `null` | Model iterations per turn; null is unlimited. |
| `extensions` | object | `{}` | Vendor request fields keyed `<wire-family>:<dotted.path>`, e.g. `openai.chat:provider`. |
| `cost` | object | `{"show":true}` | `show`: boolean. |
| `tools` | object | see below | |
| `plugins` | object | `{}` | `{ "<plugin-id>": { "allow_user_messages": false } }`. |
| `skills` | object | see below | |
| `mcpServers` | object | `{}` | Servers by name; a name may hold letters, digits, `-`, `_`, and not `__`. |

`ui` is not a `service.json` field: the service ignores it, and the CLI reads
the interface preferences from `cli.json`.

## Nested blocks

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

`raep_limits` (service-wide, each integer `> 0` unless noted):
`replay_capacity` `2000`, `replay_bytes` `8388608`, `max_concurrent_jobs` `8`,
`job_output_retention_s` `86400`, `idempotency_capacity` `4096`,
`max_queued_inputs` `8`, `max_frame_bytes` `1048576`, `max_artifact_bytes`
`16777216`, `max_export_bytes` `67108864`, `export_ttl_s` `3600`,
`max_connections` `64`, `command_timeout_ms` (`1..=600000`) `120000`.

## tools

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
| `plugin_messages.enabled` | boolean | `true` | Allow plugin-injected user messages. |
| `plugin_messages.max_messages_per_turn` | integer >= 0 | `2` | |
| `plugin_messages.max_bytes` | integer >= 0 | `1048576` | |
| `plugin_messages.allow_media` | boolean | `false` | |

Precedence: with `enabled` empty or absent every otherwise available tool is
eligible; a nonempty `enabled` allows only those exact names; `disabled`
removes a tool regardless. The lists are captured at session creation, survive
restarts and forks, and a delegated session inherits its parent's restrictions
(allowlists intersect, deny lists combine). Approval rules cannot bring back a
filtered tool. Use a new session to test a change.

Names are what the model calls: built-in names, `mcp__<server>__<tool>` for MCP
tools, and the declared name for plugin tools.

## skills

`enabled` (bool, `true`), `paths` (array, `[]`; extra roots after the user
root), `interop` (bool, `true`; also read `.agents/skills`), `allow_scripts`
(bool, `false`; registers `skill_script`, which is not sandboxed), `max_skills`
(integer >= 1, `128`), and `limits`: `max_skill_file_bytes` `1048576`,
`max_body_bytes` `65536`, `default_resource_bytes` `262144`,
`recommended_lines` `500`, `max_shebang_bytes` `4096`,
`max_script_output_bytes` `1048576`, `max_script_model_bytes` `32768`,
`default_script_timeout_ms` `120000`, `max_script_timeout_ms` `600000`.

A skill's `allowed-tools` frontmatter is parsed and listed, but it never
pre-approves a call.

## mcpServers

Each entry is local (`command`, `args`, `env`) or remote (`url`, `headers`);
exactly one of `command` and `url` is set for an enabled server, and a name with
both or with neither is rejected. Fields: `command` (string, `""`), `url`
(string or null, `null`), `args` (array, `[]`), `env` (object, `{}`), `headers`
(object, `{}`), `enabled` (bool, `true`), `allow` (array, `[]`; empty means
every tool), `deny` (array, `[]`; wins over `allow`). `allow` and `deny` use the
server's own tool names, without the `mcp__<server>__` prefix. A local child
gets only `env` and `PATH`.

## Built-in tools

The callable name is what `tools.enabled` and `tools.disabled` match.

| Name | Purpose and parameters |
| --- | --- |
| `read` | Read a text file with paging, or attach an image. `path`, `lines` (`{start,end}`), `tail`, `pattern`, `context`, `invert`, `ignore_case`, `count_only`, `max_matches`; bounded by `read_limits`. |
| `write` | Create or replace a whole file: `path`, `content`. |
| `edit` | Search-and-replace edits: `path` plus `edits` (each `old`, `new`, optional `occurrence`) or `old_string`/`new_string`; each search matches exactly once unless an occurrence is given. |
| `shell` | Run a script in the workspace: `script`, `shell` (default `sh`), `cwd`, `env`, `timeout_ms` (0 is unbounded when `allow_indefinite`), `detach`, `max_output_bytes`, `stdin`, `stdin_blob`, `merge_stderr`, `summary_patterns`, `summary_lines`; bounded by `shell_limits` and `command_max_model_bytes`. |
| `grep` | Search files line by line with a regular expression, honoring `.gitignore` and skipping binaries; returns `path:line: text`. `pattern`, `path`, `glob`, `ignore_case`, `max_matches`, `offset`. |
| `todo` | Replace the session's visible task checklist: the full list with a status per item. |
| `plan` | Durable Markdown plans: `propose`, `list`, `get`, `set_status` (pending or canceled), `delete`. |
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

Every built-in name, to copy into `tools.enabled` or `tools.disabled`:

```
read write edit shell grep todo plan manage_jobs
spawn_agent inspect_agent message_agent list_agents wait_agent stop_agent delete_agent ask_delegator
skill skill_resource skill_script
```

`skill_script` appears only when `skills.allow_scripts` is true; the three
`skill*` tools only when `skills.enabled` is true. The delegation tools are
always registered, and `spawn_agent` is refused when the agent has no
`delegates` or the session already sits at `delegation.max_depth`.

## Plugin tools

Plugins supply tools too. They are registered into the same registry, so the
model sees one list and a call follows the same approval path. The plugin owns
their names and behavior: they are not built-ins, and they are not documented
here. Plugin-contributed catalogue entries are owned by the plugin as well.
Installed plugins live in `~/.config/norte-code/plugins` (or
`NORTE_CODE_PLUGINS`), with `sources.json` recording where each came from;
`norte service plugins list` shows them.
