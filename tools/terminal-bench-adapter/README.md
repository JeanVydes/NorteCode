# harbor-norte-agent

Harbor installed-agent adapter that runs the [Norte](https://github.com/JeanVydes/NorteCode)
CLI headless (`norte -p "<prompt>"`) inside a Terminal-Bench task container.

## Install

```sh
uv pip install -e tools/terminal-bench-adapter
```

## Usage

```sh
SUBQ_API_KEY=... harbor run -p <task> -a harbor_norte_agent.norte:NorteAgent \
  -m subq-savant-latest --ak binary=$HOME/.cargo/bin/norte
```

Credentials are not forwarded from the host. Pass the key harbor should export
into the container explicitly, either in the environment of the `harbor` call or
through the agent config's `env` map:

```yaml
agents:
  - agent: harbor_norte_agent.norte:NorteAgent
    model: subq-savant-latest
    kwargs: { binary: /home/me/.cargo/bin/norte }
    env: { SUBQ_API_KEY: "${SUBQ_API_KEY}" }
```

### Options (`--ak key=value`)

| Key | Default | Meaning |
| --- | --- | --- |
| `binary` | `~/.cargo/bin/norte` | Host path of the Norte binary, uploaded into the container. |
| `working_dir` | `/app` | Directory where Norte runs. |
| `timeout_sec` | `1800` | Passed to `--timeout` (max silence between events). |
| `agent` | – | Passed to `--agent`. |
| `provider` | – | Passed to `--provider`. |
| `model` | – | Passed to `--model`; falls back to Harbor's `-m` model. |
| `thinking` | – | Passed to `--thinking`. |
| `session_persists` | `false` | Adds `--persists`. |

## Configuration

The container gets a **synthetic** configuration, never the host's
(`harbor_norte_agent/config.py`):

- `service.json` – one agent, `norte`, with only the `shell` tool, and **no**
  default model or provider. Model and provider are a separate layer: the run
  picks them with `--provider`/`--model` from the catalogue, so the same agent
  is reused for every model the benchmark is run with.
- `providers.json` – the provider catalogue; for now only `subq`
  (`SUBQ_API_KEY`, `https://api.subq.ai/v1`, OpenAI schema).
- `models.json` – the model catalogue; for now `subq-savant-latest`.

Adding a model means adding an entry to `DEFAULT_MODELS` (and a provider to
`DEFAULT_PROVIDERS` when it is a new endpoint).

## Token usage

Norte is invoked with `--transcript`, so the adapter rebuilds an ATIF
trajectory from the JSONL log (`norte.txt`) and stores it in the Harbor context
metadata. Token counts and cost are not guessed: the transcript carries no
usage, so they stay empty.
