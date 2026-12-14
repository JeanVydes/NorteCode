# norte-code-tui

The Norte Code terminal interface, built on [terminalui](https://github.com/JeanVydes/terminalui).
This is the client the `norte` binary delegates to.

It talks to the raep server and owns the screen: a retained-mode tree of
typed views, central focus management, and a strict raep state machine
that never pretends to be attached when it is not.

**PR #39 migration:** See the [cutover ledger](ARCHITECTURE.md#raep-2-cutover-ledger-pr-39)
for current wiring, build blockers and acceptance checks. Visible controls
are not evidence that a host authorizes the action.

Interface inventory:

- Every catalogue view: sessions, models, jobs, telemetry, host,
  plugins, costs, live status, themes.
- Chat with honest connection state, Ctrl+R to re-attach, Ctrl+T to switch themes.
- Models page with provider expansion and key prompts for providers that need one.
- Ask-user overlay for questions the host parks a turn on.
- Alt+1..9 to switch tabs, Ctrl+P for commands, Ctrl+C to copy and Ctrl+Q to quit.
- Multiline composer, mouse text selection, and keyboard navigation.
