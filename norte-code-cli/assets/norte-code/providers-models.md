# providers.json and models.json

Both live in the configuration directory next to `service.json` and the
service reads them at startup. `norte service catalog` prints what they say;
`norte service providers` edits the providers.

Unknown keys inside a wire, a model or a reasoning block are parse errors, so a
typo fails the catalogue instead of being ignored.

## providers.json

`providers` is a map keyed by provider id.

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `name` | string | `""` | Display name; falls back to the provider id. |
| `doc` | string or null | `null` | Documentation URL. |
| `environment_keys` | array of strings | `[]` | Environment variables that may hold the key, tried in order. Never put a key here. |
| `wires` | array of wire objects | `[]` | |

A wire: `api` (string, required) is the full base URL, HTTP or HTTPS with a host
and no embedded credentials. `schema` is required: `openai` (chat completions),
`anthropic` (Messages), `google` (`generateContent`) or `responses` (OpenAI
Responses). `auth` is optional: `bearer` (`Authorization: Bearer`), `x_api_key`
(`x-api-key`), `x_goog_api_key` (`x-goog-api-key`) or `disabled`. When absent
the schema decides: `bearer` for `openai` and `responses`, `x_api_key` for
`anthropic`, `x_goog_api_key` for `google`. `headers` (object, `{}`) adds static
headers. `quirks` (array, `[]`) takes `no_stream_usage`, `no_prompt_cache_key`
or `no_prompt_cache_breakpoints`, restricted per wire: `openai` accepts
`no_stream_usage` and `no_prompt_cache_key`; `responses` accepts
`no_prompt_cache_key` and `no_prompt_cache_breakpoints`; `anthropic` accepts
`no_prompt_cache_breakpoints`; `google` accepts none.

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
| `reasoning.budget_supported` | boolean | `false` | Whether the provider takes a token budget. |

`supported_params` values (unknown names fail parsing): `temperature`, `top_p`,
`top_k`, `min_p`, `top_a`, `frequency_penalty`, `presence_penalty`,
`repetition_penalty`, `logit_bias`, `max_output_tokens`, `stop_sequences`,
`seed`, `tools`, `tool_choice`, `logprobs`, `top_logprobs`, `reasoning`,
`reasoning_effort`, `include_reasoning`, `response_format`,
`structured_output`, `verbosity`.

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
