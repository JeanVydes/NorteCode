# Configuration

Norte Code reads two kinds of file: its own settings, and the catalogue of
providers and models.

**Server settings** are `service.json`, merged from two optional files:

1. `$XDG_CONFIG_HOME/norte-code/service.json`, else
   `~/.config/norte-code/service.json`, else `%APPDATA%\norte-code\service.json`.
2. `<workspace>/.norte-code/service.json` in the service working directory. The
   project overlay wins key by key over the user file.

**Client settings** are `cli.json`, read only by the `norte` CLI and the TUI from
`$XDG_CONFIG_HOME/norte-code/cli.json`, else `~/.config/norte-code/cli.json`,
else `%APPDATA%\norte-code\cli.json`. They do not load a project `cli.json`
overlay.

The client never reads `service.json`, `providers.json` or `models.json`; the
server owns execution, configuration and catalogue discovery.

**The catalogue** is two files beside the server configuration, not inside it:
`providers.json` and `models.json`. They are written empty when missing, never
fetched, and never overwritten once they exist.

The service settings are merged deeply: JSON objects merge key by key, arrays
and scalars replace the user value, and missing keys keep their defaults. The
service envelope does not report unknown keys, so use
`norte service config validate` to catch them. Every field is optional unless
the tables say otherwise.

`version` must be `1`. A value that fails validation stops startup with an error
that names the field; it is never silently replaced. The catalogue files are
validated the same way, and a missing or malformed one names the file to fill in
or fix.

Edit `service.json` with `norte service config get|set|validate`: `set` writes
only when the result still loads.

## Example

```json
{
  "version": 1,
  "default_agent": "norte-code",
  "agents": [{
    "name": "norte-code",
    "description": "Default assistant",
    "default_provider": "openrouter",
    "default_model": "anthropic/claude-sonnet-4",
    "tools": {
      "disabled": ["shell"],
      "confinement": {"sandbox": {"enabled": true}}
    }
  }]
}
```

## Remote service

Set `service_type` to `remote` in `cli.json`, `service_url` to the service base
URL, and `service_auth` to the raw bearer token when authentication is enabled.
The service runs in its own working directory: its workspace, project
instructions and overlay are the ones on the machine that runs it, and a
client's current directory is never sent as one.

## Service envelope and agents

Without an `agents` key, the loader accepts a single-agent object at the root;
its `id` becomes `default_agent` (or `norte-code` when the flat file omits it), and `raep_limits` stays service-wide.
When `agents` is present it must be nonempty, every entry must explicitly set a unique `id` and
`default_agent` must name an entry. The bundled `default/service.json` is the
initial file on disk, so it may set values different from the schema defaults,
such as extra profiles.

Providers and models live in `providers.json` and `models.json`; an agent only
names its default pair. The catalogue is the only authority on what a model
accepts. The server exposes every named agent, and `cli.json.agent_id` selects
which one the CLI attaches to.

## Compaction

Eager compaction never splits a tool call from its result, and runs at most once
per turn. `/compact` triggers the same path on demand. A failed summary leaves
the old history and session id unchanged, and compaction always uses the
session's provider, model and effective reasoning.

## Retry

Only rate limits, provider overload, server errors and transport errors are
retried. A retry storm is one line in the transcript, and the count resets after
each completed request.

## Reasoning

`default` is `"auto"`, `"off"`, an effort name such as `"low"`, `"xhigh"` or
`"max"`, or `{"budget": 2048}`. The value is checked against the selected model
before the turn starts, so an effort is accepted only where the model declares
it. `/reasoning` overrides it for the session.

## Approvals

`approvals.allow` and `approvals.deny` contain tool names. A denied tool is
refused before it runs; an allowed tool runs. Denial wins when both lists name
the same tool. These rules apply to every session and outlive the turn that
wrote them: a session rule is kept with the session and survives a restart, and
a global rule lives in this file. The engine consults them immediately before a
tool call runs, so nothing pauses for a person, and a denied call reaches the
model as a result it reads like a failure and can adapt to.

`/agent approve <tool>` and `/agent deny <tool>` edit the same rules from the
interface, and `/agent forget <tool>` removes one.

## Tools

`tools.enabled` and `tools.disabled` take the callable tool names, which are
the built-in ones, `mcp__<server>__<tool>` for MCP tools, and the declared name
for plugin tools. A nonempty `enabled` allows only those names, an empty one
keeps every otherwise available tool, and `disabled` always wins. The lists are
captured at session creation, so test a change in a new session, and a delegated
session inherits its parent's restrictions.

`tools.confinement.workspace_only` confines tool paths to the workspace.
`tools.confinement.sandbox` wraps `shell` in bubblewrap on Linux or
`sandbox-exec` on macOS; a host without them fails the call rather than running
it unsandboxed. `skill_script` is outside that sandbox.

## MCP servers

Each entry is local (`command`, `args`, `env`) or remote (`url`, `headers`), and
exactly one of `command` and `url` is required for an enabled server. `allow`
and `deny` use the server's own tool names, without the `mcp__<server>__`
prefix. A local child gets only `env` and `PATH`.

## Skills

Skills are directories with a `SKILL.md`, discovered under the executable's
`assets/skills`, the user `skills/`, `~/.agents/skills` when `interop` is on,
each `skills.paths` entry, `<workspace>/.norte-code/skills` and
`<workspace>/.agents/skills`. `allow_scripts` registers `skill_script`, which
is not sandboxed.

## Extensions

Keys are `<wire-family>:<dotted.path>`, for example `openai.chat:provider` or
`anthropic.messages:metadata.user_id`. The value is JSON passed to the matching
wire only: a dotted path is applied inside the body, and a path that collides
with a field the adapter set is a typed error.

Sampling controls the neutral request carries (`temperature`, `top_p`, `top_k`,
`min_p`, `top_a`, `frequency_penalty`, `presence_penalty`, `repetition_penalty`,
`logit_bias`, `seed`, `stop`, `max_tokens`, `logprobs`) are set by the host, not
by this file; use an extension for any other vendor field.

<!-- generated by tools/config_docs.py: do not edit -->
### Generated reference: service.json

| Key | Type | Default | Allowed | Notes |
| --- | --- | --- | --- | --- |
| `agents` | array of Agent | see below |  | Agents exposed by the service. |
| `agents.<index>` | Agent |  |  |  |
| `agents.<index>.approvals` | object |  |  | Approval rules that outlive one session. |
| `agents.<index>.approvals.allow` | array of string | `[]` |  | Tool names always allowed across sessions. |
| `agents.<index>.approvals.allow.<index>` | string |  |  |  |
| `agents.<index>.approvals.ask` | array of string | `[]` |  | Require a fresh, invocation-bound decision from a trusted responder. |
| `agents.<index>.approvals.ask.<index>` | string |  |  |  |
| `agents.<index>.approvals.deny` | array of string | `[]` |  | Tool names always denied across sessions. |
| `agents.<index>.approvals.deny.<index>` | string |  |  |  |
| `agents.<index>.author` | string or null | `null` |  | Person or organization that publishes the agent. |
| `agents.<index>.compaction` | object |  |  | Compaction settings. |
| `agents.<index>.compaction.enabled` | boolean | `true` |  | Whether compaction may run. |
| `agents.<index>.compaction.keep_recent` | integer | `6` | >= 1 | How many recent messages to keep verbatim. |
| `agents.<index>.compaction.threshold` | number | `0.9` | <= 1.0, > 0.0 | The used-context fraction that triggers it. |
| `agents.<index>.compaction.trigger` | string |  | `idle` or `eager` | When automatic compaction may run. |
| `agents.<index>.default_model` | string or null | `null` |  | The model a new session uses when none is named. |
| `agents.<index>.default_provider` | string or null | `null` |  | The provider a new session uses when none is named. |
| `agents.<index>.default_subagent_delegation` | string or null | `null` |  | Agent a delegation uses when the request names none. |
| `agents.<index>.delegates` | array of string | `[]` |  | Agent ids this profile may delegate to. |
| `agents.<index>.delegates.<index>` | string |  |  |  |
| `agents.<index>.delegation` | object |  |  | How much delegation one turn may start and keep. |
| `agents.<index>.delegation.child_idle_ttl_s` | integer | `172800` | >= 60, <= 31536000 | Idle time after a child's last completed interaction before archiving it. |
| `agents.<index>.delegation.max_concurrent` | integer | `3` | >= 1, <= 64 | Direct children that may run concurrently for one parent. Set `delegates: []` to disable delegation; omit this bound to keep its positive default. |
| `agents.<index>.delegation.max_depth` | integer | `3` | >= 1, <= 8 | How deep a chain of child sessions may go. |
| `agents.<index>.delegation.max_held_messages` | integer | `20` | >= 1, <= 1000 | How many parent messages are replayed when a child finishes. |
| `agents.<index>.description` | string or null | `null` |  | Human-readable description. |
| `agents.<index>.extensions` | object | `{}` |  | Vendor request extras, keyed `<wire-family>:<dotted.path>`. |
| `agents.<index>.id` | string |  |  | Stable identifier of this agent, written by hand in `service.json`. |
| `agents.<index>.max_iterations` | integer or null | `null` | >= 1 | How many model iterations one turn may run, or `None` for no limit. |
| `agents.<index>.mcpServers` | object of keys to McpServerConfig |  |  | MCP servers whose tools the agent may call. |
| `agents.<index>.mcpServers.<key>` | McpServerConfig |  |  |  |
| `agents.<index>.mcpServers.<key>.allow` | array of string | `[]` |  | The tools of this server that may reach the model. |
| `agents.<index>.mcpServers.<key>.allow.<index>` | string |  |  |  |
| `agents.<index>.mcpServers.<key>.args` | array of string | `[]` |  | Its arguments, in order. |
| `agents.<index>.mcpServers.<key>.args.<index>` | string |  |  |  |
| `agents.<index>.mcpServers.<key>.command` | string | `""` |  | The program to run, for a local server. |
| `agents.<index>.mcpServers.<key>.deny` | array of string | `[]` |  | The tools of this server that never reach the model. |
| `agents.<index>.mcpServers.<key>.deny.<index>` | string |  |  |  |
| `agents.<index>.mcpServers.<key>.enabled` | boolean | `true` |  | Whether the server is started. Off lets an entry be kept without paying for its process on every run. |
| `agents.<index>.mcpServers.<key>.env` | object of keys to string | `{}` |  | Extra environment variables for the child. |
| `agents.<index>.mcpServers.<key>.env.<key>` | string |  |  |  |
| `agents.<index>.mcpServers.<key>.headers` | object of keys to string | `{}` |  | The headers every request to a remote server carries. |
| `agents.<index>.mcpServers.<key>.headers.<key>` | string |  |  |  |
| `agents.<index>.mcpServers.<key>.url` | string or null | `null` |  | The endpoint, for a remote server. |
| `agents.<index>.mcp_limits` | object |  |  | Limits shared by every configured MCP server. |
| `agents.<index>.mcp_limits.request_timeout_ms` | integer | `60000` | >= 1000, <= 600000 | Deadline for a handshake, tool listing or tool call. |
| `agents.<index>.name` | string | `"norte-code"` |  | The label a person reads: the rail of the terminal interface is the only place it is shown. Nothing refers to an agent by it. |
| `agents.<index>.origin_url` | string or null | `null` |  | Optional URL of a remote JSON definition for this agent. |
| `agents.<index>.plugins` | object of keys to PluginPolicyConfig |  |  | Plugin permissions, keyed by the name the plugin reports. |
| `agents.<index>.plugins.<key>` | PluginPolicyConfig |  |  |  |
| `agents.<index>.plugins.<key>.allow_user_messages` | boolean | `false` |  | Whether this plugin may request user-role messages. |
| `agents.<index>.plugins.<key>.capabilities` | array of `read_history` or `read_context` or `activate_context` or `transform_context` or `observe_session` or `read_state` or `write_state` or `run_session_tool` or `restrict_tools` or `restrict_skills` or `supervise_jobs` or `read_work_result` or `apply_inference_layer` or `evaluate_inference` or `select_inference_route` or `message_child_work` or `contribute_prompt` or `compose_turn_prompt` or `guide_compaction_summary` or `select_compaction_retention` or `prepare_context` or `request_budgeted_summary` |  |  | Host-mediated operations allowed for this plugin in the current agent profile. Empty by default. A manifest declaration is also required at invocation. |
| `agents.<index>.plugins.<key>.capabilities.<index>` | PluginCapability |  | `read_history`, `read_context`, `activate_context`, `transform_context`, `observe_session`, `read_state`, `write_state`, `run_session_tool`, `restrict_tools`, `restrict_skills`, `supervise_jobs`, `read_work_result`, `apply_inference_layer`, `evaluate_inference`, `select_inference_route`, `message_child_work`, `contribute_prompt`, `compose_turn_prompt`, `guide_compaction_summary`, `select_compaction_retention`, `prepare_context`, `request_budgeted_summary` |  |
| `agents.<index>.provider_http` | object |  |  | Transport bounds shared by every provider adapter. |
| `agents.<index>.provider_http.connect_max_retries` | integer | `3` | >= 0, <= 10 | Attempts made while establishing a connection. |
| `agents.<index>.provider_http.connect_timeout_ms` | integer | `10000` | >= 1, <= 60000 | Deadline for one connection attempt. |
| `agents.<index>.provider_http.request_timeout_ms` | integer | `120000` | >= 1, <= 3600000 | Deadline for the whole request, including the streamed body. |
| `agents.<index>.provider_http.stream_idle_timeout_ms` | integer | `300000` | >= 1, <= 3600000 | Time a stream may send no bytes before it is treated as stuck. |
| `agents.<index>.reasoning` | object |  |  | The default reasoning setting. |
| `agents.<index>.reasoning.default` | any | `"auto"` |  | `auto`, `off`, an effort name, or a `{budget}` object. |
| `agents.<index>.retry` | object |  |  | Automatic retries for transient provider failures. |
| `agents.<index>.retry.backoff_ms` | integer | `5000` | >= 0, <= 600000 | The first fallback wait when the provider gives no `retry_after`, in milliseconds. It doubles on each attempt, up to `max_delay_ms`. |
| `agents.<index>.retry.max_attempts` | integer | `4` | >= 0, <= 10 | Retries after the first failure (0–10). Zero disables retries. |
| `agents.<index>.retry.max_delay_ms` | integer | `60000` | >= 0, <= 600000 | The longest wait the host will accept, in milliseconds. |
| `agents.<index>.skills` | object |  |  | Agent Skills settings. |
| `agents.<index>.skills.allow_scripts` | boolean | `false` |  | Whether `skill_script` is registered. Off by default. |
| `agents.<index>.skills.enabled` | boolean | `true` |  | Whether skills are discovered and their tools registered. |
| `agents.<index>.skills.interop` | boolean | `true` |  | Also read the `.agents/skills` interoperability roots. |
| `agents.<index>.skills.limits` | object |  |  | Bounds applied while discovering skills and running their scripts. |
| `agents.<index>.skills.limits.default_resource_bytes` | integer | `262144` | >= 1 | Largest file returned by `skill_resource`. |
| `agents.<index>.skills.limits.default_script_timeout_ms` | integer | `120000` | >= 1 | Timeout used when a script call asks for none. |
| `agents.<index>.skills.limits.max_body_bytes` | integer | `65536` | >= 1 | Largest body returned by the `skill` tool. |
| `agents.<index>.skills.limits.max_script_model_bytes` | integer | `32768` | >= 1 | Script output that reaches the model per stream. |
| `agents.<index>.skills.limits.max_script_output_bytes` | integer | `1048576` | >= 1 | Script output kept per stream. |
| `agents.<index>.skills.limits.max_script_timeout_ms` | integer | `600000` | >= 1 | Longest timeout a script call may ask for. |
| `agents.<index>.skills.limits.max_shebang_bytes` | integer | `4096` | >= 1 | Longest shebang line accepted from a bundled script. |
| `agents.<index>.skills.limits.max_skill_file_bytes` | integer | `1048576` | >= 1 | Largest `SKILL.md` accepted. |
| `agents.<index>.skills.limits.recommended_lines` | integer | `500` | >= 1 | Line count after which a skill reports a warning. |
| `agents.<index>.skills.max_skills` | integer | `128` | >= 1 | The largest number of valid skills kept. |
| `agents.<index>.skills.paths` | array of string | `[]` |  | Extra discovery roots, in order, after the user root. |
| `agents.<index>.skills.paths.<index>` | string |  |  |  |
| `agents.<index>.system_prompt` | string or null | `null` |  | A system prompt override; `None` uses the built-in default. |
| `agents.<index>.tools` | object |  |  | Tool switches. |
| `agents.<index>.tools.auto_turn_on_job_end` | boolean | `true` |  | Whether a finished job starts a turn by itself. |
| `agents.<index>.tools.command_max_model_bytes` | integer | `131072` | >= 1024, <= 1048576 | Bytes of each `command` stream and summary that reach the model. |
| `agents.<index>.tools.confinement` | object |  |  | How far a tool may reach. |
| `agents.<index>.tools.confinement.sandbox` | object |  |  | Command sandbox settings. |
| `agents.<index>.tools.confinement.sandbox.enabled` | boolean | `false` |  | Whether `command` runs inside the platform sandbox. |
| `agents.<index>.tools.confinement.sandbox.network` | boolean | `false` |  | Whether the sandboxed command may use the network. |
| `agents.<index>.tools.confinement.sandbox.writable` | array of string | `[]` |  | Extra directories writable inside the sandbox, in addition to the workspace. Relative paths are resolved against the workspace; paths that do not exist are ignored. |
| `agents.<index>.tools.confinement.sandbox.writable.<index>` | string |  |  |  |
| `agents.<index>.tools.confinement.workspace_only` | boolean | `true` |  | Whether tool paths are confined to the workspace. |
| `agents.<index>.tools.disabled` | array of string | `[]` |  | Tools a new session does not get, by the name the model would call them. |
| `agents.<index>.tools.disabled.<index>` | string |  |  |  |
| `agents.<index>.tools.enabled` | array of string | `[]` |  | Exact tool names a new session may get. Empty leaves all otherwise available tools eligible; `disabled` always takes precedence. |
| `agents.<index>.tools.enabled.<index>` | string |  |  |  |
| `agents.<index>.tools.plugin_messages` | object |  |  | Policy for user-role messages plugins ask the host to add. |
| `agents.<index>.tools.plugin_messages.allow_media` | boolean | `false` |  | Whether a plugin message may carry media parts. |
| `agents.<index>.tools.plugin_messages.enabled` | boolean | `true` |  | Whether any plugin message effect is applied. |
| `agents.<index>.tools.plugin_messages.max_bytes` | integer | `1048576` | >= 0 | How large one message may be, counting text and inline media bytes. |
| `agents.<index>.tools.plugin_messages.max_messages_per_turn` | integer | `2` | >= 0 | How many messages one turn may inject. |
| `agents.<index>.tools.read_limits` | object |  |  | Size and output bounds for the `read` tool. |
| `agents.<index>.tools.read_limits.max_file_bytes` | integer | `16777216` | >= 1 | Largest file the tool opens. |
| `agents.<index>.tools.read_limits.max_line_width` | integer | `500` | >= 1 | Width at which a long line is cut. |
| `agents.<index>.tools.read_limits.max_lines` | integer | `2000` | >= 1 | Number of lines returned by a read without a line range. |
| `agents.<index>.tools.read_limits.max_matches` | integer | `200` | >= 1 | Number of matches returned by a regex read. |
| `agents.<index>.tools.read_limits.max_output_bytes` | integer | `65536` | >= 1 | Largest text the tool returns. |
| `agents.<index>.tools.shell_limits` | object |  |  | Runtime bounds for a shell call and the job it may become. |
| `agents.<index>.tools.shell_limits.allow_indefinite` | boolean | `true` |  | Whether a request of `0` runs without a bound. |
| `agents.<index>.tools.shell_limits.default_timeout_ms` | integer | `120000` | >= 1, <= 86400000 | Bound used when the request asks for none, in milliseconds. |
| `agents.<index>.tools.shell_limits.max_timeout_ms` | integer | `600000` | >= 1, <= 86400000 | Ceiling for a requested bound, in milliseconds. |
| `agents.<index>.tools.verbose_tool_output_chars` | integer | `4000` | >= 1, <= 100000 | Longest tool output the verbose client renderer shows. |
| `agents.<index>.version` | integer | `1` | `1` | Schema revision. Must be [`CONFIG_VERSION`]. |
| `default_agent` | string | `"norte-code"` |  | Agent selected for new RAEP attachments. |
| `fixed_recipes` | object of keys to FixedRecipeConfig |  |  | Fixed recipes from the operator's service document, never the workspace. |
| `fixed_recipes.<key>` | FixedRecipeConfig |  |  |  |
| `fixed_recipes.<key>.model` | string |  |  | Operator file-catalog model identifier. |
| `fixed_recipes.<key>.owner` | string |  |  | The name a loaded plugin reports to the host. |
| `fixed_recipes.<key>.parent` | string |  |  | Profile of the parent invoking the action. |
| `fixed_recipes.<key>.profile` | string |  |  | Existing authorized child profile. |
| `fixed_recipes.<key>.provider` | string |  |  | Operator file-catalog provider identifier. |
| `fixed_recipes.<key>.system` | string |  |  | Fixed system text. Not accepted in action arguments. |
| `fixed_recipes.<key>.task` | string |  |  | Fixed user text. Not accepted in action arguments. |
| `plugin_composition` | object |  |  | Operator-selected order and exclusive strategies. This is not an execution grant. |
| `plugin_composition.bundled` | array or null |  |  | Operator selection of packaged plugins. Absent uses executable defaults; empty selects none. |
| `plugin_composition.bundled.<index>` | PluginId |  |  |  |
| `plugin_composition.fallback_models` | object of keys to object of keys to array of string |  |  | Explicit alternate models by profile and provider. No entry means no alternate, regardless of the models present in the catalogue or declared by a plugin. |
| `plugin_composition.fallback_models.<key>` | object of keys to array of string |  |  |  |
| `plugin_composition.priorities` | object of keys to integer | `{}` |  | Lower numbers run first among all currently ready plugins. Default is zero. |
| `plugin_composition.priorities.<key>` | integer |  |  |  |
| `plugin_composition.strategies` | object of keys to PluginId | `{}` |  | Exact implementation selected for each ambiguous strategy point. |
| `plugin_composition.strategies.<key>` | PluginId |  |  |  |
| `raep_limits` | object |  |  | Capacity and retention limits owned by the RAEP host. |
| `raep_limits.command_timeout_ms` | integer | `120000` | >= 1, <= 600000 | Deadline for handling one command. |
| `raep_limits.export_ttl_s` | integer | `3600` | >= 1 | Seconds a generated bundle can be downloaded. |
| `raep_limits.idempotency_capacity` | integer | `4096` | >= 1 | Turn request fingerprints kept for idempotency. |
| `raep_limits.job_output_retention_s` | integer | `86400` | >= 1 | Seconds a finished job's output is kept. |
| `raep_limits.max_artifact_bytes` | integer | `16777216` | >= 1 | Largest accepted uploaded artifact. |
| `raep_limits.max_concurrent_jobs` | integer | `8` | >= 1 | Jobs that may run at once. |
| `raep_limits.max_concurrent_subagents_global` | integer or null |  | >= 1 | Optional host-wide budget across all parents, independent of each parent's profile. Set only in the user service configuration. Omitting it disables the global cap. |
| `raep_limits.max_connections` | integer | `64` | >= 1 | Concurrent WebSocket and SSE clients. |
| `raep_limits.max_export_bytes` | integer | `67108864` | >= 1 | Largest exported bundle. |
| `raep_limits.max_frame_bytes` | integer | `1048576` | >= 1 | Largest accepted frame. |
| `raep_limits.max_queued_inputs` | integer | `8` | >= 1 | Inputs waiting behind a running turn. |
| `raep_limits.replay_bytes` | integer | `8388608` | >= 1 | Bytes retained across replay frames. |
| `raep_limits.replay_capacity` | integer | `2000` | >= 1 | Frames kept for replay. |
| `tool_policy` | object |  |  | Distinct authorities activated with the host configuration. Project files may supply only the workspace boundary; they cannot replace the host one. |
| `tool_policy.host` | object |  |  | A mandatory boundary, not a grant. An absent allowlist adds no restriction; an explicit empty list disables every tool. Deny and fresh-ask always win. |
| `tool_policy.host.ask` | array of string | `[]` |  | Tools that always require invocation-specific confirmation. |
| `tool_policy.host.ask.<index>` | string |  |  |  |
| `tool_policy.host.deny` | array of string | `[]` |  | Tools this authority prohibits. |
| `tool_policy.host.deny.<index>` | string |  |  |  |
| `tool_policy.host.only` | array or null | `null` |  | Only these registered tool identities may be offered or admitted. |
| `tool_policy.host.only.<index>` | string |  |  |  |
| `tool_policy.workspace` | object |  |  | A mandatory boundary, not a grant. An absent allowlist adds no restriction; an explicit empty list disables every tool. Deny and fresh-ask always win. |
| `tool_policy.workspace.ask` | array of string | `[]` |  | Tools that always require invocation-specific confirmation. |
| `tool_policy.workspace.ask.<index>` | string |  |  |  |
| `tool_policy.workspace.deny` | array of string | `[]` |  | Tools this authority prohibits. |
| `tool_policy.workspace.deny.<index>` | string |  |  |  |
| `tool_policy.workspace.only` | array or null | `null` |  | Only these registered tool identities may be offered or admitted. |
| `tool_policy.workspace.only.<index>` | string |  |  |  |
| `version` | integer | `1` | `1` | Schema revision. Must be [`CONFIG_VERSION`]. |

### Generated reference: cli.json

| Key | Type | Default | Allowed | Notes |
| --- | --- | --- | --- | --- |
| `agent_id` | string | `"norte-code"` |  | Agent identifier sent when attaching to the service. |
| `charts` | object |  |  | Visual settings shared by chart widgets. |
| `charts.contrast` | integer | `75` | >= 0, <= 255 | Contrast of the halftone ramp, from 0 to 100. |
| `charts.density` | integer | `82` | >= 0, <= 255 | Probability that a candidate dot is drawn, from 0 to 100. |
| `charts.dot_size` | string |  | `small` or `medium` or `large` | Character scale for halftone chart marks. |
| `diff_style` | string |  | `unified` or `split` | How the diff of an `edit` call is drawn. |
| `interactive_tool_review` | boolean | `false` |  | Explicitly offer private single-invocation review in the authenticated terminal UI. |
| `norte_code_skill` | boolean | `true` |  | Install the built-in Norte Code operations skill on CLI startup. |
| `prompt_protocol` | string |  | `legacy` or `raep2_http_sse_local` | The protocol for a headless prompt, independent of service lifecycle. |
| `queue_mode` | string | `"queue"` |  | What happens to a message typed while a turn is running: `reject`, `queue` or `interrupt`. An unknown value is reported beside the ones the client knows instead of failing the whole file, so the renderer can name them. |
| `service_auth` | string or null | `null` |  | Optional raw bearer token for the service. |
| `service_type` | string |  | `local` or `remote` | The service type configured for the CLI. |
| `service_url` | string | `"http://127.0.0.1:8787"` |  | The service endpoint used by the CLI. |
<!-- end generated -->
