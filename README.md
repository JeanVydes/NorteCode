# Norte Code

**An extensible coding-agent runtime.** Norte Code combines a Rust daemon,
the RAEP 2 protocol, and a noninteractive command-line client. The daemon owns
execution, authorization and persistence. Clients use the same contracts
without loading runtime extensions themselves.

This development branch targets daemon and headless CLI only. The previous TUI
is preserved in Git and is not part of the active workspace.

## Use Norte Code

Build the current checkout with `cargo build --locked --bin norte`. Configure
a provider and model as described below. In the workspace you intend to use:

```sh
norte service up
norte service status
norte --persists --prompt "Explain this workspace."
norte --session-id SESSION --prompt "Continue."
norte operations
```

Use the session ID reported when the durable session is created. To inspect a
discovered session-scoped read operation, send one JSON object on stdin:

```sh
printf '{"limit":10}' | norte --session-id SESSION read-operation \
  --name norte.history.page --version 1
```

Use the exact name, version, and input schema from `norte operations`. The
headless reader does not convert mutating contracts into read operations.
The daemon authorizes access to the chosen session independently of discovery.
For remote usage, configure the service URL and credentials in user settings;
see the [configuration guide](CONFIG.md).

## Providers and models

Norte Code includes OpenAI, Anthropic, and Google wire adapters. Provider and
model entries are managed separately. Add a provider and its API wire with
the CLI:

```sh
norte service providers add my-provider --name "My Provider" --keys MY_PROVIDER_API_KEY
norte service providers add-wire my-provider \
  --schema openai \
  --base-url https://api.example.com/v1 \
  --auth bearer
```

Add model entries to `models.json`, or install a trusted catalogue plugin that
provides models dynamically. The API key value stays in the environment or in
the private `secrets.json` file. See [provider configuration](guide/src/guides/configure-a-provider.md)
for complete examples.

## Extend the service

Norte Code supports plugins for tools, slash commands, widgets, and catalogues.
Plugins run as native libraries, so install them only from sources you trust.

```sh
norte service plugins list
```

Add plugins and configure local or remote MCP servers using the [plugin guide](guide/src/guides/plugins.md)
and [CLI reference](guide/src/reference/cli.md).

## Documentation

- [Getting started](guide/src/getting-started.md)
- [Configuration reference](guide/src/reference/configuration.md)
- [CLI reference](guide/src/reference/cli.md)
- [Plugins and security](guide/src/guides/plugins.md)
- [Norte model and tool library](https://github.com/JeanVydes/Norte)
- [Changelog](CHANGELOG.md)

## License

MIT. See [LICENSE](LICENSE).
