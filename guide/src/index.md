# Norte Code

**A terminal client for the Norte service.** The service owns configuration,
catalogues, plugins, sessions and execution; the `norte` CLI and the TUI talk
to it over HTTP.

## Start here

1. [Getting started](getting-started.md) — install it, start the service,
   name a model and run your first prompt.
2. [Configure a provider](guides/configure-a-provider.md) — the two catalogue
   files and where your API key goes.

## Everyday use

- [Plans](plans.md) — proposals the model saves for your approval.
- [Subagents](subagents.md) — how a session spawns, messages and stops children.
- [Approve a tool](guides/approve-a-tool.md) — `/allow`, `/deny`, and what
  happens when a call is refused.
- [Use the sandbox](guides/use-the-sandbox.md) — contain what `shell` can reach.
- [Plugins](guides/plugins.md) — install, update and trust third-party plugins.

## Reference

- [CLI](reference/cli.md) — every subcommand and flag.
- [Configuration](reference/configuration.md) — every config key.
- [Protocol](reference/protocol.md) — the request and event stream, for a
  client of your own.
- [Events](reference/events.md) — what each server event means, and which ones
  end a turn or need an action.
- [Glossary](reference/glossary.md) — the words this guide uses.
- [FAQ](faq.md) — server, TUI, costs, sandbox defaults.
