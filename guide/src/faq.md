# FAQ

## Is there a server to start?

Yes. The CLI is a stateless client. Start the local service with
`norte service up`, or set `service_type` to `remote` and
`service_url` in `cli.json`.

## Is there a TUI?

Yes. `norte` opens the TUI, and `norte tui` attaches it to a running
service without restarting anything.

## Does it work with OpenRouter?

Yes. OpenRouter is an OpenAI-compatible chat endpoint: add it to
`providers.json` with `"schema": "openai"`. Upstream routing is a vendor field,
so it goes in the agent's `extensions` as
`"openai.chat:provider": {"order": ["deepinfra"]}`.

## Does it compute costs?

No. It only reports what the provider reported. A request the provider did
not price stays unpriced, never treated as free.

## Is my code sent anywhere else?

The only network destination is the model endpoint you configured. The
catalogue is two local files, telemetry is local SQLite, and there is no
remote crash reporting, update check or analytics.

## Are commands sandboxed by default?

No. `tools.confinement.sandbox.enabled` defaults to `false`: the default is
an argument gate, not OS isolation, so `shell` may reach outside the
workspace. Enable it with `"tools": {"confinement": {"sandbox": {"enabled": true}}}`
in `service.json` — see [Use the sandbox](guides/use-the-sandbox.md).
`skill_script` runs outside the command sandbox and stays opt-in.
