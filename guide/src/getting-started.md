# Getting started

## Install

```sh
cargo install --git https://github.com/JeanVydes/NorteCode --branch main norte-code-cli --force
```

`--force` reinstalls the binary, so the same command is how you update to the
latest `main` build. You need Rust 1.88 or newer.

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
norte
```

With no subcommand, `norte` opens the TUI: it restarts the local service in the
current directory when no other TUI is open, and attaches when one is. Type
your first message and press Enter. `norte tui` attaches without restarting
anything.

The footer shows the todo list, the running session totals and a suggestion
for the command you are typing. Type `/help` for the chat commands, `/exit` or
Ctrl-D to leave.

## Inspect what happened

```sh
norte service status
norte service telemetry overview --window day
```

`telemetry` is local request counts, tokens, cache, tools and latency. It never
leaves the machine.

## Where data lives

Sessions, plans and telemetry live in SQLite under the data directory
(`~/.local/share/norte-code/sessions.db` on Linux). `server.pid` and
`server.log` live under `~/.local/state/norte-code`. Deleting the database
deletes the local history; it is not a cache.
