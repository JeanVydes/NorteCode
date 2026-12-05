# cli.json

Read by the CLI and the TUI from `$XDG_CONFIG_HOME/norte-code/cli.json`. The
TUI does not load the project overlay. Changes take effect in a new client, not
in the running one.

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `service_url` | string | `"http://127.0.0.1:8787"` | Flat service endpoint used by the CLI. |
| `service_auth` | string or null | `null` | Flat bearer token. |
| `service_type` | `"local"` or `"remote"` | `"local"` | Remote rejects start, stop and restart. |
| `agent_id` | string | `"norte-code"` | Agent named at attachment. |
| `norte_code_skill` | boolean | `true` | Install the managed skill at startup; `false` removes it. |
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

## ui (TUI only)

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
