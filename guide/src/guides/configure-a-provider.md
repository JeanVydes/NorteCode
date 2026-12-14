# Configure a provider

There is no per-provider configuration. A provider is an entry in
`providers.json`, a model is an entry in `models.json`, and the agent only
says which pair a new session opens on:

```json
{
  "agents": [
    {
      "name": "norte-code",
      "default_provider": "openrouter",
      "default_model": "anthropic/claude-sonnet-4"
    }
  ]
}
```

A provider and a model are two values, never one string: a model id may carry
slashes of its own, so `provider/model` is a display label only.

## The two catalogue files

Both live beside `service.json` and are yours to edit. Nothing is fetched or
bundled: a missing file is written empty and the next error names it.

`providers.json` — who serves models, over which wires:

```json
{
  "providers": {
    "openai": {
      "name": "OpenAI",
      "environment_keys": ["OPENAI_API_KEY"],
      "wires": [{ "api": "https://api.openai.com/v1", "schema": "openai" }]
    }
  }
}
```

`models.json` — every model, each naming its provider:

```json
{
  "models": [
    {
      "id": "gpt-5",
      "provider_id": "openai",
      "name": "GPT-5",
      "limit": { "context": 400000, "output": 128000 },
      "modalities": { "input": ["text", "image"], "output": ["text"] },
      "supported_params": ["tools", "temperature", "structured_output", "max_output_tokens"],
      "reasoning": {
        "default_enabled": true,
        "default_effort": "medium",
        "supported_efforts": ["none", "low", "medium", "high", "xhigh"],
        "budget_supported": true
      }
    }
  ]
}
```

`limit.output` describes the model's ceiling. Declare `max_output_tokens` in
`supported_params` only if the model accepts that control. Without it, a
normal turn leaves the output length to the wire's default. A fallback with
a higher or unknown ceiling must support the control to honor the original
route's limit. Operations that require an explicit budget still need it.

The wire schemas are `openai` (chat completions, the shape every compatible
vendor speaks), `responses` (OpenAI Responses), `anthropic` and `google`.
`norte service providers add-wire` picks one; when several exist and none is
named, the order is OpenAI, Anthropic, Google, Responses. The credential
header follows from the schema unless the wire sets `auth`.

## The key

A key comes from the provider's `environment_keys` (tried in order, first
set and non-blank wins), then from `secrets.json` beside the config
(mode 0600, keyed by provider id). A provider that names none needs no key
— that is what a local endpoint uses.

If the key is still missing when you pick a model in `/models`, a masked
prompt asks for it and saves it. There is no plaintext key field
in `service.json`: the environment and the 0600 file are the sources.

## Common providers

OpenAI, Anthropic and Google are the three native wires; OpenRouter is
OpenAI-compatible chat at `https://openrouter.ai/api/v1`. Upstream routing
on OpenRouter is a vendor extension, configured in `providers.json`.

A local endpoint needs no key at all — just a provider entry with a wire
pointing at `http://127.0.0.1:8080/v1` and the model in `models.json`.

## Why did it fail?

- **No model selected** — set `default_provider` and `default_model`, or
  pick one with `/models`.
- **Unknown provider/model** — not in `providers.json` / `models.json`. The
  error lists what you have.
- **Missing key** — the error names every variable it tried.
- **Wrong wire** — `/debug` prints the effective model and wire, never the
  base URL or the key.
- **A typo in a file** — the error names the file, the line and every value
  that would have worked.

Never put keys in the repository. Keys are redacted from command output
and never reach a log or a model event.

## Observe provider HTTP from an embedding host

In a Rust host, enable the `otel` feature of `norte-code-agent` and pass
`VendorModels.with_telemetry(telemetry)` as the model factory. The
`norte::otel::Telemetry` value takes the tracer and meter your host owns.
Enabling the feature alone does nothing: plain `VendorModels` stays unobserved.

This observes one logical HTTP operation through the end of the response body,
not one model turn or one span per retry. Norte Code does not start an exporter
or add trace propagation headers. Session usage, billing and request history
still come from the existing ledger, not from HTTP spans.
