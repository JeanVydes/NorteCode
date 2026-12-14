# Getting started

## Install

```sh
cargo build --locked --bin norte
```

The development binary is `target/debug/norte`. Use it in the examples
if you do not have this checkout's executable on PATH. Rust 1.94 or newer
is required.

## Start the service and name a model

The service reads its configuration from the platform config directory
(`~/.config/norte-code` on Linux), merged with an optional
`.norte-code/service.json` project overlay. The CLI reads only `cli.json`.

```sh
norte service up
norte service logs --live
```

Models come from two files you own beside the config: `providers.json` (who
serves models) and `models.json` (the models). Nothing is fetched or bundled.
Check what the service sees:

```sh
norte service catalog
```

Then export the key your provider names:

```sh
export OPENROUTER_API_KEY=sk-or-...
```

See [Configure a provider](guides/configure-a-provider.md) for the file shapes
and where keys come from.

## Run your first prompt

```sh
norte --persists --prompt "Explain this workspace."
norte --session-id SESSION --prompt "Continue."
norte operations
```

Use the session ID returned on stderr by the first prompt. A successful
headless prompt writes its settled answer to stdout. Discovery lists the
read contracts that this client understands; access to the chosen session
is authorized when the operation is invoked. The previous TUI is not part
of this candidate.

## Inspect what happened

```sh
norte service status
norte service logs --follow
```

## Where data lives

Sessions and telemetry live in SQLite under the data directory
(`~/.local/share/norte-code/sessions.db` on Linux). `server.pid` and
`server.log` live under `~/.local/state/norte-code`. Deleting the database
deletes the local history; it is not a cache.
