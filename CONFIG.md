# Configuration

Norte Code reads two kinds of file: its own settings, and the catalogue of
providers and models.

**Server settings** are `service.json`, merged from two optional files:

1. `$XDG_CONFIG_HOME/norte-code/service.json`, else
   `~/.config/norte-code/service.json`, else `%APPDATA%\norte-code\service.json`.
2. `<workspace>/.norte-code/service.json` in the service working directory. The project overlay wins key by key over the user file.

**Client settings** are `cli.json`, read only by `norte-code`:

The CLI and TUI read `$XDG_CONFIG_HOME/norte-code/cli.json`, else
`~/.config/norte-code/cli.json`, else `%APPDATA%\norte-code\cli.json`.
They do not load a project `cli.json` overlay.

The client never reads `service.json`, `providers.json` or `models.json`; the
server owns execution, configuration and catalogue discovery.

**The catalogue** is two files beside the server configuration, not inside it:
`providers.json` and `models.json`. They are written empty when missing, never
fetched, and never overwritten once they exist.

The service settings are merged deeply: JSON objects are merged key by key, so a
project overlay can override one nested field without dropping its siblings.
Arrays and scalars replace the user value. Missing keys keep their defaults.
Unknown keys do not take effect. The standalone agent and CLI config loaders
can collect unknown-key warnings; the service envelope and TUI do not report them. Every field is optional unless stated
otherwise.

`version` must be `1`. A value that fails validation stops startup with an error
that names the field; it is never silently replaced. The catalogue files are
validated the same way, and a missing or malformed one names the file to fill in
or fix.

## Example

```json
{
  "version": 1,
  "default_agent": "norte-code",
  "agents": [{
    "name": "norte-code",
    "description": "Default assistant",
    "origin_url": null,
    "author": null,
    "default_provider": "openrouter",
    "default_model": "anthropic/claude-sonnet-4",
    "compaction": {
      "enabled": true,
      "threshold": 0.90,
      "trigger": "idle",
      "keep_recent": 6
    },
    "retry": {
      "max_attempts": 4,
      "max_delay_ms": 60000,
      "backoff_ms": 5000
    },
    "provider_http": {
      "connect_max_retries": 3,
      "connect_timeout_ms": 10000,
      "request_timeout_ms": 120000,
      "stream_idle_timeout_ms": 300000
    },
    "delegation": {
      "max_depth": 3,
      "max_concurrent": 3,
      "max_held_messages": 20
    },
    "mcp_limits": {
      "request_timeout_ms": 60000
    },
    "reasoning": { "default": "auto" },

    "max_iterations": null,
    "extensions": {},
    "cost": { "show": true },
    "tools": {
      "enabled": [],
      "disabled": [],
      "verbose_tool_output_chars": 4000,
      "read_limits": {
        "max_file_bytes": 16777216,
        "max_output_bytes": 65536,
        "max_lines": 2000,
        "max_matches": 200,
        "max_line_width": 500
      }
    },
    "skills": {
      "limits": {
        "max_skill_file_bytes": 1048576,
        "max_body_bytes": 65536,
        "default_resource_bytes": 262144,
        "recommended_lines": 500,
        "max_shebang_bytes": 4096,
        "max_script_output_bytes": 1048576,
        "max_script_model_bytes": 32768,
        "default_script_timeout_ms": 120000,
        "max_script_timeout_ms": 600000
      }
    },
    "mcpServers": {}
  }],
  "raep_limits": {
    "replay_capacity": 2000,
    "replay_bytes": 8388608,
    "max_concurrent_jobs": 8,
    "job_output_retention_s": 86400,
    "idempotency_capacity": 4096,
    "max_queued_inputs": 8,
    "max_frame_bytes": 1048576,
    "max_artifact_bytes": 16777216,
    "max_export_bytes": 67108864,
    "export_ttl_s": 3600,
    "max_connections": 64,
    "command_timeout_ms": 120000
  }
}
```

## Service envelope and agents

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `version` | integer | `1` | Schema revision; must be `1`. |
| `default_agent` | string | `"norte-code"` | Agent selected for new attachments. |
| `agents` | array | one default agent | Named server-owned agent definitions. |
| `raep_limits` | object | see below | Service host capacity and retention limits. |

Without an `agents` key, the loader accepts a single-agent object at the root;
its `name` also becomes `default_agent`. `raep_limits` remains service-wide.
When `agents` is present it must be nonempty and `default_agent` must name an
entry. The bundled `default/service.json` is the initial file on disk; it can
set values different from the schema defaults below (such as extra profiles).

| Agent key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `version` | integer | `1` | Must be `1`. |
| `name` | nonempty string | `"norte-code"` | Unique agent ID. |
| `description`, `origin_url`, `author` | string or null | `null` | Profile metadata. |
| `default_provider`, `default_model` | string or null | `null` | Set together to an available catalogue pair; do not split a model ID on slashes. |
| `delegates` | array of agent IDs | `[]` | Unique configured profiles this agent may spawn; empty disables delegation. |
| `default_subagent_delegation` | string or null | `null` | Default child profile; when set it must appear in `delegates`. `subagent` is a legacy alias. When unset, unnamed delegation targets the parent profile and still requires that profile in `delegates`. |
| `compaction` | object | see below | Automatic context compaction. |
| `retry` | object | see below | Bounded retries for transient provider failures. |
| `provider_http` | object per agent | see below | Transport policy for provider requests. |
| `delegation` | object per agent | see below | Bounds for child sessions. |
| `mcp_limits` | object per agent | see below | Shared MCP request timeout. |
| `reasoning` | object | see below | Default reasoning setting. |
| `system_prompt` | string or `null` | `null` | Replaces the built-in base prompt; null uses the built-in prompt. Direct sessions add workspace context after it. Delegated sessions use the target profile override verbatim when set. |
| `approvals` | object | `{"allow":[],"deny":[]}` | Tool-wide rules that outlive a session. |
| `max_iterations` | integer `>= 1` or `null` | `null` | Model iterations per turn; `null` is unlimited. |
| `extensions` | object | `{}` | Vendor request fields keyed `<wire-family>:<dotted.path>`. |
| `cost` | object | `{"show":true}` | Whether to display reported cost. |
| `tools` | object | see below | Tool switches and confinement. |
| `skills` | object | see below | Agent Skills discovery and execution. |
| `plugins` | object | `{}` | Per-plugin permissions; see `tools.plugin_messages` below. |
| `mcpServers` | object | `{}` | MCP servers whose tools the agent may call. |

Providers and models live in
`providers.json` and `models.json`; an agent only names its default pair. The
configuration never overrides a model's capabilities — the catalogue is the
only authority on what a model accepts. The RAEP server exposes every named
agent; `cli.json.agent_id` selects which one the CLI attaches to.

## `providers.json`

The providers a session may use. Each entry is a provider id and what is needed
to reach it:

```json
{
  "providers": {
    "openrouter": {
      "name": "OpenRouter",
      "doc": "https://openrouter.ai",
      "environment_keys": ["OPENROUTER_API_KEY"],
      "wires": [
        { "api": "https://openrouter.ai/api/v1", "schema": "openai" }
      ]
    }
  }
}
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | string | `""` | The display name. |
| `doc` | string or `null` | `null` | A documentation URL. |
| `environment_keys` | array of strings | `[]` | Environment variables that may hold the key, tried in order. |
| `wires` | array of wires | `[]` | The API surfaces this provider serves. |

A wire:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `api` | string | — | The full base URL requests go to. |
| `schema` | `"openai"`, `"responses"`, `"anthropic"` or `"google"` | — | The request/answer shape the surface speaks. |
| `auth` | `"bearer"`, `"x_api_key"`, `"x_goog_api_key"` or `"disabled"` | schema's own | The credential header, when it is not the one the schema implies. |

Wire `quirks` is an optional array of exceptions that apply to every model on
that endpoint. The accepted values depend on the wire.

| Wire | Quirks |
| --- | --- |
| `openai` | `no_stream_usage`, `no_prompt_cache_key` |
| `responses` | `no_prompt_cache_key`, `no_prompt_cache_breakpoints` |
| `anthropic` | `no_prompt_cache_breakpoints` |
| `google` | None |

`openai` is the chat completions surface every compatible vendor speaks;
`responses` is the OpenAI Responses API, `anthropic` is Messages, and `google` is `generateContent`. The credential header
follows from the schema unless a wire names one — `bearer` is
`Authorization: Bearer`, `x_api_key` is `x-api-key`, `x_goog_api_key` is
`x-goog-api-key`, and `disabled` sends none. A key is not written in this file.
It comes from the environment first, named by `environment_keys` and tried in
order; if none is set, the client reads `${XDG_CONFIG_HOME}/norte-code/secrets.json`,
which is written with mode 0600. Selecting a model from `/model` or `/models`
when the key is still missing opens a masked prompt and saves what you type to
`secrets.json`. Keys are held in the client's redacted `ApiKey` type and never
enter a model event, a log or a child process.

When a provider serves several wires and no explicit override is supplied, the order is
`openai`, then `anthropic`, `google`, then `responses`.

## `models.json`

Every model, with the provider that serves it, as a flat list. A model is
identified by the pair `(id, provider_id)`, so two providers may serve the same
id without either shadowing the other, and an id may carry slashes of its own.

```json
{
  "models": [
    {
      "id": "anthropic/claude-sonnet-4",
      "provider_id": "openrouter",
      "canonical_slug": "openrouter/anthropic/claude-sonnet-4",
      "name": "Claude Sonnet 4",
      "modalities": { "input": ["text", "image"], "output": ["text"] },
      "limit": { "context": 200000, "output": 64000 },
      "supported_params": ["tools", "temperature", "top_p"],
      "reasoning": { "default_enabled": true, "supported_efforts": ["low", "medium", "high"] }
    }
  ]
}
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `id` | string | — | The id the provider expects in a request. |
| `provider_id` | string | — | The `providers.json` entry that serves it. |
| `canonical_slug` | string | `""` | A stable label such as `openrouter/anthropic/claude-sonnet-4`; what the UI shows. |
| `name` | string | `""` | The display name. |
| `description` | string or `null` | `null` | A one-line description. |
| `family` | string or `null` | `null` | The model family, such as `claude`. |
| `knowledge` | string or `null` | `null` | The knowledge cutoff. |
| `release_date` | string or `null` | `null` | The release date. |
| `last_updated` | string or `null` | `null` | The last update date. |
| `open_weights` | boolean | `false` | Whether the weights are open. |
| `modalities.input` | array of strings | `[]` | Accepted inputs: `text`, `image`, `audio`, `video`, `document`. |
| `modalities.output` | array of strings | `[]` | Produced outputs, same names. |
| `limit.context` | integer or `null` | `null` | The context window, in tokens. |
| `limit.output` | integer or `null` | `null` | The largest output, in tokens. |
| `status` | `"deprecated"`, `"beta"` or absent | absent | Where the model is in its life. |
| `supported_params` | array of strings | `[]` | The request fields the model accepts. |
| `supported_params_complete` | boolean | `false` | Treats omitted generation parameters as unsupported when the list is authoritative. |
| `quirks` | object keyed by wire schema | `{}` | Exceptions for this model, added to the selected wire's quirks. |
| `pricing.input` | number or `null` | `null` | USD per input token, for reference only. |
| `pricing.output` | number or `null` | `null` | USD per output token, for reference only. |
| `pricing.cached` | number or `null` | `null` | USD per cached-input token, for reference only. |
| `reasoning.mandatory` | boolean | `false` | The model always reasons; it cannot be asked not to. |
| `reasoning.default_enabled` | boolean | `false` | Reasoning is on unless a request turns it off. |
| `reasoning.default_effort` | string or `null` | `null` | The effort used when a request names none. |
| `reasoning.supported_efforts` | array of strings | `[]` | The efforts accepted: `none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`. |
| `reasoning.budget_supported` | boolean | `false` | Whether a token budget is accepted. `supports_budget` is an alias. |

`supported_params` is a closed set, and a name it does not know is a read error
rather than a silent "not supported": `frequency_penalty`, `include_reasoning`,
`logit_bias`, `logprobs`, `max_output_tokens`, `min_p`, `presence_penalty`, `reasoning`,
`reasoning_effort`, `repetition_penalty`, `response_format`, `seed`, `stop_sequences`,
`structured_output`, `temperature`, `tool_choice`, `tools`, `top_a`, `top_k`,
`top_logprobs`, `top_p`, `verbosity`.

The spellings `max_tokens` and `stop` are accepted on read. Leave
`supported_params_complete` false when a source only confirms some parameters.
For a model whose Responses endpoint rejects cache markers, declare
`"quirks": {"responses": ["no_prompt_cache_breakpoints"]}`. The catalogue
rejects exceptions that the selected adapter cannot apply.

Pricing is kept for reference and is never a source of cost: Norte Code reports
what the provider said a request cost and derives nothing from a list price.

## `compaction`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `true` | Whether automatic compaction may run. |
| `threshold` | number in `(0,1]` | `0.90` | Fraction of the model context that triggers a summary. |
| `trigger` | `"idle"` or `"eager"` | `"idle"` | `idle` compacts at a turn boundary; `eager` compacts at the first safe request boundary inside a turn. |
| `keep_recent` | integer `>= 1` | `6` | Recent messages copied verbatim into the new session. |

Eager compaction never splits a tool call from its result, and runs at most once
per turn. `/compact` triggers the same path on demand. A failed summary leaves
the old history and session id unchanged.

Compaction always uses the session's provider, model and effective reasoning.

## `retry`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `max_attempts` | integer `0..=10` | `4` | Retries after the first failure. `0` disables retries. |
| `max_delay_ms` | integer `0..=600000` | `60000` | Upper bound for one wait. |
| `backoff_ms` | integer `0..=600000` | `5000` | First fallback wait; doubles on each attempt. |

Only rate limits, provider overload, server errors and transport errors are
retried. Quota, authentication and malformed requests fail immediately. A retry
resumes the same session with no new input, so the user message is never
appended twice.

`retry` controls what happens after a provider call fails. `provider_http`
controls the transport underneath each call. They are separate policies and
are not added together.

## `provider_http`

This block is per agent and applies to every provider adapter used by it.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `connect_max_retries` | integer `0..=10` | `4` | Attempts made while establishing a connection. |
| `connect_timeout_ms` | integer `1..=60000` | `10000` | Deadline for one connection attempt. |
| `request_timeout_ms` | integer `1..=3600000` | `120000` | Deadline for the whole request. Must not be shorter than `connect_timeout_ms`. |
| `stream_idle_timeout_ms` | integer `1..=3600000` | `300000` | Time a stream may send no bytes before it is treated as stuck. |

## `delegation`

This block is per agent and bounds the child sessions that agent can create.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `max_depth` | integer `1..=8` | `3` | Deepest chain of child sessions. |
| `max_concurrent` | integer `1..=64` | `3` | Child sessions that may run at once. |
| `max_held_messages` | integer `1..=1000` | `20` | Delegate queue size: parent messages held for a running child and replayed when it finishes. |
| `child_idle_ttl_s` | integer `60..=31536000` | `172800` | Archive an idle child session after this many seconds since its last attach or work interaction (48 hours). Archiving preserves its history; attaching or messaging it makes it active again. |

The agent's `delegates` list still decides which profiles may be spawned. These
limits only bound how many children run and how deep they go.

## `mcp_limits`

This block is per agent and is shared by every server in `mcpServers`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `request_timeout_ms` | integer `1000..=600000` | `60000` | Deadline for a handshake, tool listing or tool call. |

## `raep_limits`

This block is service-wide, outside `agents`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `replay_capacity` | integer `> 0` | `2000` | Frames kept for replay. |
| `replay_bytes` | integer `> 0` | `8388608` | Bytes retained across replay frames. |
| `max_concurrent_jobs` | integer `> 0` | `8` | Jobs that may run at once. |
| `job_output_retention_s` | integer `> 0` | `86400` | Seconds finished job output is kept. |
| `idempotency_capacity` | integer `> 0` | `4096` | Turn request fingerprints kept. |
| `max_queued_inputs` | integer `> 0` | `8` | Inputs waiting behind a running turn. |
| `max_frame_bytes` | integer `> 0` | `1048576` | Largest accepted frame. |
| `max_artifact_bytes` | integer `> 0` | `16777216` | Largest accepted uploaded artifact. |
| `max_export_bytes` | integer `> 0` | `67108864` | Largest exported bundle. |
| `export_ttl_s` | integer `> 0` | `3600` | Seconds a generated bundle can be downloaded. |
| `max_connections` | integer `> 0` | `64` | Concurrent WebSocket and SSE clients. |
| `command_timeout_ms` | integer `1..=600000` | `120000` | Deadline for handling one command. |

`NORTE_CODE_REPLAY_CAPACITY` and `NORTE_CODE_MAX_CONNECTIONS` still override the
matching fields when they are set to positive values.

## `reasoning`

`default` is `"auto"`, `"off"`, an effort name such as `"low"`, `"xhigh"` or
`"max"`, or `{"budget": 2048}`. `--reasoning` overrides it for one run or
resume. The value is checked against the selected model before the turn starts,
so `xhigh` and `max` are accepted only where the model declares them.

## `approvals`

`approvals.allow` and `approvals.deny` contain tool names. A denied tool is
refused before it runs; an allowed tool runs. Denial wins when both lists name
the same tool. These rules apply to every session. In the interactive prompt,
`/allow <tool> [session|global]` and `/deny <tool> [session|global]` edit the
same rules; `session` is the default and `global` writes this file.

A rule outlives the turn it was written in. A session rule is kept with the
session and survives a restart; a global rule lives in this file. The engine
consults the rule immediately before a tool call runs: nothing pauses for a
person, and a denied call reaches the model as a result it reads like a failure
and can adapt to.


## Remote service

Set `service_type` to `remote`, `service_url` to the service base URL, and
`service_auth` to the raw bearer token when authentication is enabled. The
service runs in its own working directory: its workspace, project instructions,
skills, tools, providers, and session database belong to that machine. A
client's current directory is not sent as a workspace during session attach.

The server listens on `127.0.0.1:8787` by default. `NORTE_CODE_BIND` changes
the listening address; `NORTE_CODE_AUTH_TOKEN` configures a bearer token.
For network access use TLS through a reverse proxy or an encrypted tunnel.
The service itself serves HTTP. Protect the server's environment and files,
since its tools execute with the server process's permissions.

The TUI reconnects its event stream and asks for events after its last
contiguous sequence. If the replay journal no longer holds them, the client
warns and reloads the saved history after an active turn finishes. Output that
was never persisted cannot be reconstructed. Session creation retries reuse an
idempotency key while the server process remains running; its key cache is not
persisted across a server restart.

## `cli.json`

The CLI-only file contains:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `service_url` | string | `"http://127.0.0.1:8787"` | RAEP service endpoint. |
| `norte_code_skill` | boolean | `true` | Install the CLI-managed Norte Code skill at startup; `false` removes the managed skill. |
| `service_type` | `"local"` or `"remote"` | `"local"` | Local enables lifecycle commands; remote rejects start/stop/restart. |
| `service_auth` | string or `null` | `null` | Raw bearer token. Leave `null` for an unauthenticated local service. |
| `agent_id` | string | `"norte-code"` | Agent identifier sent during RAEP attachment. |
| `service.url` | string | see below | TUI-only connection URL; required if `service` is present. |
| `service.token` | string or `null` | `null` | TUI-only bearer token. |
| `ui` | object | see below | TUI preferences. |
| `verbosity` | `"low"`, `"medium"` or `"high"` | `"medium"` | `low` shows the answer alone, `medium` also shows that tools run and that the model is thinking, `high` adds reasoning, tool arguments and results. Legacy CLI setting; TUI display settings are under `ui`. |
| `queue_mode` | `"reject"`, `"queue"` or `"interrupt"` | `"queue"` | What a message typed while a turn runs does. `queue` steers it into the running turn, `interrupt` cancels that turn first. |
| `diff_style` | `"unified"` or `"split"` | `"unified"` | How an `edit` call is drawn: a patch (`-`/`+`) or two columns before/after. |
| `charts.contrast` | integer `0..=100` | `75` | Strength of the halftone dot ramp. |
| `charts.density` | integer `0..=100` | `82` | Coverage of candidate dots in halftone charts. |
| `charts.dot_size` | `"small"`, `"medium"` or `"large"` | `"medium"` | Character scale used by line, pie and radar charts. |
| `service_lifecycle` | object | see below | Tokio workers and local service process timings. |
| `reconnect` | object | see below | Client reconnect backoff. |
| `retention` | object | see below | Client transcript and console retention. |

The three runtime blocks are client-owned. They never change a model request.
Liveness and readiness probe timeouts stay fixed and are not configurable.

| `service_lifecycle` key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `tokio_workers` | integer `1..=1024` | `4` | Worker threads for a service started by this CLI. `NORTE_CODE_TOKIO_WORKERS` wins when set. The CLI clamps the result to available CPUs. |
| `startup_wait_ms` | integer `> 0` | `60000` | Time to wait for the local service to report ready. |
| `startup_poll_ms` | integer `> 0` | `150` | Interval between readiness checks. Must not exceed `startup_wait_ms`. |
| `stop_wait_ms` | integer `> 0` | `10000` | Time to wait for a graceful stop. |
| `stop_poll_ms` | integer `> 0` | `100` | Interval between process checks while stopping. Must not exceed `stop_wait_ms`. |
| `kill_settle_ms` | integer `0..=10000` | `200` | Grace after sending a kill signal. |

| `reconnect` key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `retry_base_ms` | integer `1..=60000` | `400` | Delay before the first reconnect. |
| `retry_max_ms` | integer `1..=3600000` | `5000` | Largest delay between reconnects. Must be at least `retry_base_ms`. |
| `give_up_attempts` | integer `1..=20` | `3` | Failed attempts before the client reports giving up. |
| `healthy_stream_s` | integer `1..=3600` | `10` | Time a healthy stream must stay open before resets are cleared. |

| `retention` key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `transcript_max_items` | integer `> 0` | `1000` | Largest number of transcript rows held in memory. |
| `transcript_keep_items` | integer `> 0` | `800` | Rows kept after a trim. Must not exceed `transcript_max_items`. |
| `console_max_lines` | integer `> 0` | `500` | Largest number of console lines held in memory. |
| `console_keep_lines` | integer `> 0` | `400` | Lines kept after a trim. Must not exceed `console_max_lines`. |

The attachment size stays at 16 MiB and has no setting. Question and review
prompt text has no character limit setting.


If `service` is present, the TUI uses its URL and token instead of the flat
keys. CLI lifecycle commands still use the flat `service_*` keys.

### `ui` (TUI only)

| Field | Type and default | Effect |
| --- | --- | --- |
| `theme` | string or null | Built-in or custom theme name. |
| `themes` | array | Custom themes; inspect existing entries before editing. |
| `rail_position` | `left`, `right`, `top`, `bottom`, `hide` | Position or hide the session rail. |
| `debug` | boolean, false | Show performance overlay. |
| `show_tool_output` | boolean, false | Default expansion of tool details and shell output; individual calls can be toggled. |
| `tool_verbosity` | boolean, false | Group reasoning and tool activity into expandable blocks. |
| `chart_density` | integer 2 through 6, default 4 | Chart glyph density. |
| `chart_contrast` | number 0.25 through 4.0, default 1.0 | Chart glyph contrast; rounded to quarter steps. |
| `chart_dot_size` | `small`, `medium`, `large`; default `medium` | Halftone dot glyph size. |
| `reasoning` | `auto`, `low`, `medium`, `high` | Default reasoning selection. |
| `send_mode` | `steer`, `queue`, `interrupt`, `reject` | Behavior when sending during a turn. |
| `diff_mode` | `unified`, `split` | Edit diff layout. |

Built-in themes are `dark` (warm graphite and pearl, the default),
`bye_retina` (soft white and muted plum), `bone` (warm paper and umber),
and `amoled` (true black and silver).
Custom themes have a `name`, an optional built-in `base` (default `dark`),
and an optional `palette` with color overrides given as `#RRGGBB` (the `#`
is optional). Palette keys: `background`, `foreground`, `primary`, `secondary`,
`muted`, `accent`, `destructive`, `success`, `warning`, `border`, `ring`, and
`border_set`. Invalid color overrides leave the base color unchanged.

The old top-level `charts` settings are distinct from `ui.chart_*`.

## `tools`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | array of strings | `[]` | Tool allowlist, by exact callable name. Empty keeps all otherwise available tools eligible. |
| `disabled` | array of strings | `[]` | Tools omitted entirely from the schema and registry; always overrides `enabled`. |
| `auto_turn_on_job_end` | boolean | `false` | Start a turn when a detached job ends and the session is idle. Otherwise the report waits for the next turn. |
| `plugin_messages.enabled` | boolean | `true` | Allow plugin effects that inject user-role messages, subject to the per-plugin policy. |
| `plugin_messages.max_messages_per_turn` | nonnegative integer | `2` | Maximum plugin messages per turn. |
| `plugin_messages.max_bytes` | nonnegative integer | `1048576` | Maximum text and inline media bytes per plugin message. |
| `plugin_messages.allow_media` | boolean | `false` | Permit media parts in such messages. |
| `command_max_model_bytes` | integer `1024..=1048576` | `131072` | Bytes of each `shell` stream and summary that reach the model. The tool still captures up to its own larger ceiling; this bounds the text the model sees, eliding the middle with a marker. |
| `verbose_tool_output_chars` | integer `1..=100000` | `4000` | Longest tool output the verbose client renderer shows. |
| `read_limits.max_file_bytes` | integer `> 0` | `16777216` | Largest file the `read` tool opens. |
| `read_limits.max_output_bytes` | integer `> 0` | `65536` | Largest text `read` returns. Must not exceed `max_file_bytes`. |
| `read_limits.max_lines` | integer `> 0` | `2000` | Lines returned by a read without a line range. |
| `read_limits.max_matches` | integer `> 0` | `200` | Matches returned by a regex read. |
| `read_limits.max_line_width` | integer `> 0` | `500` | Width at which a long line is cut, in characters. |
| `shell_limits.allow_indefinite` | boolean | `true` | Whether a `shell` call asking for `timeout_ms: 0` runs without a bound. Off, the default bound is applied instead. Detached jobs use the same setting. |
| `shell_limits.default_timeout_ms` | integer `1..=86400000` | `120000` | Bound applied when a `shell` call asks for none, or asks for zero while indefinite runs are off. |
| `shell_limits.max_timeout_ms` | integer `1..=86400000` | `600000` | Ceiling for a `shell` call's requested bound. A larger request is clamped to it. |
| `confinement.workspace_only` | boolean | `true` | Confine tool paths to the workspace. Off, `read`, `write`, `edit`, `grep` and `shell`'s `cwd` may name any path. A special file such as a FIFO is refused either way. |
| `confinement.sandbox.enabled` | boolean | `false` | Run `shell` inside bubblewrap (Linux) or `sandbox-exec` (macOS). |
| `confinement.sandbox.network` | boolean | `false` | Allow network access inside the sandbox. |
| `confinement.sandbox.writable` | array of paths | `[]` | Extra writable directories besides the workspace. Relative paths resolve against the workspace; missing paths are ignored. |

With `"enabled": []` (or no `enabled` key), all otherwise available tools
are eligible. When the list is nonempty, only tools whose exact callable names
appear in it are eligible. `disabled` always wins. For example:

```json
{"tools": {"enabled": ["read"], "disabled": []}}
```

This exposes only `read`. Set `"disabled": ["read"]` in that same example
and no tools are exposed. Use the names shown to the model, including
`mcp__<server>__<tool>` for MCP tools and the declared name for plugin tools.
A name in `enabled` does not activate a tool that is otherwise unavailable
(for example, a tool that is disabled is never registered). Tool approval
rules cannot bring a filtered-out tool back. These lists are captured at
session creation and retained across service restarts and forks. A delegated
session also inherits its parent's restrictions: nonempty allowlists intersect,
and deny lists combine.

`plugins.<plugin-id>.allow_user_messages` is a boolean (default `false`). Both
this flag for the named plugin and `tools.plugin_messages.enabled` must be true
for that plugin to inject a user-role message. These permissions do not enable
a tool filtered by `tools.enabled` or `tools.disabled`.

`tools.shell_limits.default_timeout_ms` may not exceed `max_timeout_ms`.
`confinement.sandbox.writable` must not contain empty paths.

`read_limits` applies to the `read` tool only. `write` and `edit` keep their own
built-in limits.

On Linux the workspace and extras are writable, the rest of the filesystem is
read-only, `/tmp` is a private tmpfs and the process tree gets new namespaces.
On macOS the seatbelt profile keeps reads, denies writes outside the workspace,
the extras and the temporary roots, and denies the network unless enabled. A
missing platform binary fails closed; there is no unsandboxed fallback.
The two halves of `confinement` are separate: the
workspace gate is a check on a tool's arguments and the sandbox is an operating
system isolation of one child process.

## `mcpServers`

Servers that speak the Model Context Protocol. An entry is either a local
program over its standard input and output, or a remote Streamable HTTP endpoint.
The block keeps the shape the rest of the ecosystem uses, so a configuration
written for another client works here unchanged. Handshakes, listings and tool
calls all use the agent's `mcp_limits.request_timeout_ms`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `<name>.command` | string | `""` | The program to run. Required for a local server. |
| `<name>.url` | string or `null` | `null` | The endpoint, for a remote server. Exactly one of `command` and `url` is set. |
| `<name>.args` | array of strings | `[]` | The program's arguments, in order. |
| `<name>.env` | object | `{}` | Environment variables for the child. A value named here is registered for redaction. |
| `<name>.headers` | object | `{}` | Headers every request to a remote server carries. |
| `<name>.enabled` | boolean | `true` | Whether the server is started. A disabled entry may be a placeholder. |
| `<name>.allow` | array of strings | `[]` | The tools of this server that may reach the model. Empty means every one it publishes. |
| `<name>.deny` | array of strings | `[]` | The tools of this server that never reach the model. `deny` wins over `allow`. |

Both lists are written as the **server** names its tools, without the
`mcp__<name>__` prefix the model sees. This is the control that matters in
practice: every tool rides in each request, so a server with sixteen tools costs
about 25k characters of schema on every turn, whether the model uses them or
not.

```json
{
  "mcpServers": {
    "everything": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-everything"],
      "deny": ["gzip-file-as-resource", "get-tiny-image"],
      "allow": ["echo", "get-sum", "get-env"]
    },
    "remote": {
      "url": "https://mcp.example.com/mcp",
      "headers": { "Authorization": "Bearer ..." }
    }
  }
}
```

A name in `allow` that the server does not publish is reported at startup rather
than ignored: the tool the host asked for would otherwise simply be absent. A
server name may hold letters, digits, `-` and `_`, and not the `__` the namespace
uses.

Inside the interactive prompt, `/mcp` lists the servers with their tools and
whether they are on, and `/mcp enable <server>` / `/mcp disable <server>`
switches one. Switching a server off keeps its process running and takes its
tools out of the next turn.

Every tool a server publishes is registered as `mcp__<name>__<tool>`, so the
server keeps its own namespace and a per-tool approval rule still names one tool.

A local child gets only the variables listed in its `env` and the `PATH`: the
ambient environment is cleared. A server that cannot start is reported and
skipped; `norte service logs` shows connection errors.

## `skills`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `true` | Discover skills and make skill tools eligible. |
| `paths` | array of paths | `[]` | Extra discovery roots, after the user root. |
| `interop` | boolean | `true` | Also read `.agents/skills` interoperability roots. |
| `allow_scripts` | boolean | `false` | Register `skill_script`. Scripts are not covered by the command sandbox. |
| `max_skills` | integer `>= 1` | `128` | Maximum number of valid skills kept. |
| `limits.max_skill_file_bytes` | integer `> 0` | `1048576` | Largest `SKILL.md` accepted. |
| `limits.max_body_bytes` | integer `> 0` | `65536` | Largest body returned by `skill`. Must not exceed `max_skill_file_bytes`. |
| `limits.default_resource_bytes` | integer `> 0` | `262144` | Largest file returned by `skill_resource`. Must not exceed `max_skill_file_bytes`. |
| `limits.recommended_lines` | integer `> 0` | `500` | Line count after which a skill reports a warning. |
| `limits.max_shebang_bytes` | integer `> 0` | `4096` | Longest shebang line accepted from a bundled script. |
| `limits.max_script_output_bytes` | integer `> 0` | `1048576` | Script output kept per stream. |
| `limits.max_script_model_bytes` | integer `> 0` | `32768` | Script output that reaches the model per stream. Must not exceed `max_script_output_bytes`. |
| `limits.default_script_timeout_ms` | integer `> 0` | `120000` | Timeout used when a script call asks for none. |
| `limits.max_script_timeout_ms` | integer `> 0` | `600000` | Longest timeout a script call may ask for. Must be at least the default. |

Skills are owned by the service. Changes to these keys take effect after
`norte service restart`; `/refresh` only rereads the client's `cli.json`.

## `extensions`

Keys are `<wire-family>:<dotted.path>`, for example `openai.chat:provider` or
`anthropic.messages:metadata.user_id`. The value is JSON and is passed through
to the matching wire only; a dotted path is applied inside the body, and a path
that collides with a field the adapter set is a typed error.

Sampling controls the neutral request carries (`temperature`, `top_p`, `top_k`,
`min_p`, `top_a`, `frequency_penalty`, `presence_penalty`, `repetition_penalty`,
`logit_bias`, `seed`, `stop`, `max_tokens`, `logprobs`) are set by the host, not
by this file; use an extension for any other vendor field.

<!-- generated by tools/config_docs.py: do not edit -->
### Generated reference: service.json

| Key | Type | Default | Allowed | Notes |
| --- | --- | --- | --- | --- |
| `agents` | array of Agent | see below |  | Agents exposed by the service. |
| `agents.<index>` | object |  |  | One server-owned agent definition. |
| `agents.<index>.approvals` | object |  |  | Approval rules that outlive one session. |
| `agents.<index>.approvals.allow` | array of string | `[]` |  | Tool names always allowed across sessions. |
| `agents.<index>.approvals.deny` | array of string | `[]` |  | Tool names always denied across sessions. |
| `agents.<index>.author` | string or null | `null` |  | Person or organization that publishes the agent. |
| `agents.<index>.compaction` | object |  |  | Compaction settings. |
| `agents.<index>.compaction.enabled` | boolean | `true` |  | Whether compaction may run. |
| `agents.<index>.compaction.keep_recent` | integer | `6` | >= 0 | How many recent messages to keep verbatim. |
| `agents.<index>.compaction.threshold` | number | `0.9` |  | The used-context fraction that triggers it. |
| `agents.<index>.compaction.trigger` | any |  | idle or eager | When an automatic compaction may run. |
| `agents.<index>.cost` | object |  |  | Cost display settings. |
| `agents.<index>.cost.show` | boolean | `true` |  | Whether to show cost in the UI and the CLI. |
| `agents.<index>.default_model` | string or null | `null` |  | The model a new session uses when none is named. |
| `agents.<index>.default_provider` | string or null | `null` |  | The provider a new session uses when none is named. |
| `agents.<index>.default_subagent_delegation` | string or null | `null` |  | Agent a delegation uses when the request names none. |
| `agents.<index>.delegates` | array of string | `[]` |  | Agent ids this profile may delegate to. |
| `agents.<index>.delegates.<index>` | string |  |  |  |
| `agents.<index>.delegation` | object |  |  | How much delegation one turn may start and keep. |
| `agents.<index>.delegation.child_idle_ttl_s` | integer | `172800` | >= 0 | Idle time after a child's last completed interaction before archiving it. |
| `agents.<index>.delegation.max_concurrent` | integer | `3` | >= 0 | How many child sessions may run at once. |
| `agents.<index>.delegation.max_depth` | integer | `3` | >= 0 | How deep a chain of child sessions may go. |
| `agents.<index>.delegation.max_held_messages` | integer | `20` | >= 0 | How many parent messages are replayed when a child finishes. |
| `agents.<index>.description` | string or null | `null` |  | Human-readable description. |
| `agents.<index>.extensions` | object | `{}` |  | Vendor request extras, keyed `<wire-family>:<dotted.path>`. |
| `agents.<index>.max_iterations` | integer or null | `null` | >= 0 | How many model iterations one turn may run, or `None` for no limit. |
| `agents.<index>.mcpServers` | object of keys to McpServerConfig |  |  | MCP servers whose tools the agent may call. |
| `agents.<index>.mcpServers.<key>` | object |  |  | One MCP server the agent may reach. |
| `agents.<index>.mcp_limits` | object |  |  | Limits shared by every configured MCP server. |
| `agents.<index>.mcp_limits.request_timeout_ms` | integer | `60000` | >= 0 | Deadline for a handshake, tool listing or tool call. |
| `agents.<index>.name` | string | `"norte-code"` |  | Stable identifier used by RAEP attachment. |
| `agents.<index>.origin_url` | string or null | `null` |  | Optional URL of a remote JSON definition for this agent. |
| `agents.<index>.plugins` | object of keys to PluginPolicyConfig |  |  | Plugin permissions, keyed by the name the plugin reports. |
| `agents.<index>.plugins.<key>` | object |  |  | What one plugin is allowed to ask the host to do. |
| `agents.<index>.provider_http` | object |  |  | Transport bounds shared by every provider adapter. |
| `agents.<index>.provider_http.connect_max_retries` | integer | `3` | >= 0 | Attempts made while establishing a connection. |
| `agents.<index>.provider_http.connect_timeout_ms` | integer | `10000` | >= 0 | Deadline for one connection attempt. |
| `agents.<index>.provider_http.request_timeout_ms` | integer | `120000` | >= 0 | Deadline for the whole request, including the streamed body. |
| `agents.<index>.provider_http.stream_idle_timeout_ms` | integer | `300000` | >= 0 | Time a stream may send no bytes before it is treated as stuck. |
| `agents.<index>.reasoning` | object |  |  | The default reasoning setting. |
| `agents.<index>.reasoning.default` | any | `"auto"` |  | `auto`, `off`, an effort name, or a `{budget}` object. |
| `agents.<index>.retry` | object |  |  | Automatic retries for transient provider failures. |
| `agents.<index>.retry.backoff_ms` | integer | `5000` | >= 0 | The first fallback wait when the provider gives no `retry_after`, in milliseconds. It doubles on each attempt, up to `max_delay_ms`. |
| `agents.<index>.retry.max_attempts` | integer | `4` | >= 0 | How many times to retry after the first failure. `0` disables retries. |
| `agents.<index>.retry.max_delay_ms` | integer | `60000` | >= 0 | The longest wait the host will accept, in milliseconds. |
| `agents.<index>.skills` | object |  |  | Agent Skills settings. |
| `agents.<index>.skills.allow_scripts` | boolean | `false` |  | Whether `skill_script` is registered. Off by default. |
| `agents.<index>.skills.enabled` | boolean | `true` |  | Whether skills are discovered and their tools registered. |
| `agents.<index>.skills.interop` | boolean | `true` |  | Also read the `.agents/skills` interoperability roots. |
| `agents.<index>.skills.limits` | object |  |  | Bounds applied while discovering skills and running their scripts. |
| `agents.<index>.skills.max_skills` | integer | `128` | >= 0 | The largest number of valid skills kept. |
| `agents.<index>.skills.paths` | array of string | `[]` |  | Extra discovery roots, in order, after the user root. |
| `agents.<index>.system_prompt` | string or null | `null` |  | A system prompt override; `None` uses the built-in default. |
| `agents.<index>.tools` | object |  |  | Tool switches. |
| `agents.<index>.tools.auto_turn_on_job_end` | boolean | `false` |  | Whether a finished job starts a turn by itself. |
| `agents.<index>.tools.command_max_model_bytes` | integer | `131072` | >= 0 | Bytes of each `command` stream and summary that reach the model. |
| `agents.<index>.tools.confinement` | object |  |  | How far a tool may reach. |
| `agents.<index>.tools.disabled` | array of string | `[]` |  | Tools a new session does not get, by the name the model would call them. |
| `agents.<index>.tools.enabled` | array of string | `[]` |  | Exact tool names a new session may get. Empty leaves all otherwise available tools eligible; `disabled` always takes precedence. |
| `agents.<index>.tools.plugin_messages` | object |  |  | Policy for user-role messages plugins ask the host to add. |
| `agents.<index>.tools.read_limits` | object |  |  | Size and output bounds for the `read` tool. |
| `agents.<index>.tools.shell_limits` | object |  |  | Runtime bounds for a shell call and the job it may become. |
| `agents.<index>.tools.verbose_tool_output_chars` | integer | `4000` | >= 0 | Longest tool output the verbose client renderer shows. |
| `agents.<index>.version` | integer | `1` | >= 0 | Schema revision. Must be [`CONFIG_VERSION`]. |
| `default_agent` | string | `"norte-code"` |  | Agent selected for new RAEP attachments. |
| `raep_limits` | object |  |  | Capacity and retention limits owned by the RAEP host. |
| `raep_limits.command_timeout_ms` | integer | `120000` | >= 0 | Deadline for handling one command. |
| `raep_limits.export_ttl_s` | integer | `3600` | >= 0 | Seconds a generated bundle can be downloaded. |
| `raep_limits.idempotency_capacity` | integer | `4096` | >= 0 | Turn request fingerprints kept for idempotency. |
| `raep_limits.job_output_retention_s` | integer | `86400` | >= 0 | Seconds a finished job's output is kept. |
| `raep_limits.max_artifact_bytes` | integer | `16777216` | >= 0 | Largest accepted uploaded artifact. |
| `raep_limits.max_concurrent_jobs` | integer | `8` | >= 0 | Jobs that may run at once. |
| `raep_limits.max_connections` | integer | `64` | >= 0 | Concurrent WebSocket and SSE clients. |
| `raep_limits.max_export_bytes` | integer | `67108864` | >= 0 | Largest exported bundle. |
| `raep_limits.max_frame_bytes` | integer | `1048576` | >= 0 | Largest accepted frame. |
| `raep_limits.max_queued_inputs` | integer | `8` | >= 0 | Inputs waiting behind a running turn. |
| `raep_limits.replay_bytes` | integer | `8388608` | >= 0 | Bytes retained across replay frames. |
| `raep_limits.replay_capacity` | integer | `2000` | >= 0 | Frames kept for replay. |
| `version` | integer | `1` | >= 0 | Schema revision. Must be [`CONFIG_VERSION`]. |

### Generated reference: cli.json

| Key | Type | Default | Allowed | Notes |
| --- | --- | --- | --- | --- |
| `agent_id` | string | `"norte-code"` |  | Agent identifier sent when attaching to the service. |
| `charts` | ChartConfig | `{"contrast":75,"density":82,"dot_size":"medium"}` |  | Configuration shared by the terminal's halftone charts. |
| `diff_style` | DiffStyle | `"unified"` |  | How an `edit` call's diff is drawn. |
| `norte_code_skill` | boolean | `true` |  | Install the built-in Norte Code operations skill on CLI startup. |
| `queue_mode` | string | `"queue"` |  | What happens to a message typed while a turn is running: `reject`, `queue` or `interrupt`. An unknown value is reported beside the ones the client knows instead of failing the whole file, so the renderer can name them. |
| `service_auth` | string or null | `null` |  | Optional raw bearer token for the service. |
| `service_type` | ServiceType | `"local"` |  | Whether lifecycle commands may manage the local service process. |
| `service_url` | string | `"http://127.0.0.1:8787"` |  | The service endpoint used by the CLI. |
<!-- end generated -->
