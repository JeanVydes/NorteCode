# harbor-norte-agent

Harbor installed-agent adapter that runs the [Norte](https://github.com/JeanVydes/NorteCode)
CLI headless (`norte -p "<prompt>"`) inside a Terminal-Bench task container.

## Install

```sh
uv pip install -e tools/terminal-bench-adapter
```

## Usage

Provide **explicit** paths to Norte's canonical `providers.json` and `models.json`, an exact provider/model pair and the name of that provider's credential variable. Set that variable in the host environment before starting Harbor. Do not use Harbor agent `env` or `--ae`: Harbor would propagate those values to all task commands, so the adapter rejects them. No provider or model is bundled, and no key file is read or uploaded. Example (replace the fixture IDs and paths with yours):

```yaml
agents:
  - agent: harbor_norte_agent.norte:NorteAgent
    model: example-model
    kwargs:
      provider: example
      providers_file: /path/to/providers.json
      models_file: /path/to/models.json
      credential_env: EXAMPLE_API_KEY
      binary: /path/to/norte
```

Only the selected route is uploaded. The provider must declare the named variable in `environment_keys`. Only that variable is passed to the service start, not to the prompt client. Other host variables are not copied. The synthetic agent offers only `shell`; never put credentials in a benchmark prompt. For deterministic credential-free CI use `tools/benchmark-harness/run.py`, not this live adapter.

## Token usage

Norte is invoked with `--transcript`, so the adapter rebuilds an ATIF
trajectory from the JSONL log (`norte.txt`) and stores it in the Harbor context
metadata. Token counts and cost are not guessed: the transcript carries no
usage, so they stay empty.
