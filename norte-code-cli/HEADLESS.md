# Headless prompts

Start the service. Use `norte agents --json` to list registered agents.

| Command | How the session gets its agent |
| --- | --- |
| `norte -a reviewer -p 'Review the diff'` | Select an existing registration. |
| `norte --agent-file architect.json -p 'Explain the design'` | Define an unregistered agent using the schema for **one agent** in `service.json`. Choose an ID that is not registered. |
| `norte -a reviewer --agent-override review.json -p 'Review the diff'` | Apply a typed patch to reviewer for this session only. |

For a full definition, supply an object such as `{"id":"architect","name":"Architect","default_provider":"fixture","default_model":"replayed","system_prompt":"Explain the design using evidence."}`, with provider and model IDs from **your** host. Host policy may require tighter limits than the schema defaults. For an existing agent, a patch such as `{"system_prompt":"Focus on concurrency.","max_iterations":2}` inherits everything else.

A missing top-level patch setting inherits the original value. JSON `null` clears nullable settings; nonnullable settings reject it. Arrays, maps and nested blocks are **replaced**, never recursively merged. An empty array or map clears a collection. Removing one map entry means supplying the replacement map without that key. CLI `--provider` and `--model` override the corresponding resolved settings before the host validates both together. A definition and `-a` conflict; a patch requires `-a`.

Use `--agent-file -` or `--agent-override -` for UTF-8 JSON from stdin; `-p -` reads the prompt there instead. Only one can consume stdin. The cap is 1 MiB per input. Custom instructions are the session's **system prompt**, not a synthetic user message.

`--persists` keeps the session without registering an agent; resume it with `--session-id ID` and no definition. A supplied `-a` must match its bound identity. Without `--persists`, the CLI attempts to delete a session it created after success, failure or handled cancellation; abrupt termination can leave it behind. Unregistered does not mean private: the conversation and the nonsecret definition can be stored. Never put secrets in prompts or agent files. Credentials, executable MCP configuration and headers belong to the host. Reference a permitted MCP resource by its registered name without its environment, headers or arguments. A session cannot grant a permission withheld by the host. A session-bound definition may delegate within its authorized profile; a delegation into an independently changing policy profile is refused rather than losing the parent’s restrictions.

The portable RAEP text bundle records a registered agent reference, not a session-bound definition. Export rejects custom/patched sessions rather than silently dropping their policy. This does not prevent restart and reattach on the original store.

Stdout contains the answer by default; `--transcript` prints recorded items, and `--raw --stream` prints protocol frames. Prompt failures produce JSON on stderr and a nonzero status. `--timeout N` bounds silence between events, not total elapsed time.

### Review one tool invocation

With an authenticated service, `norte -p 'Read the fixture' --review-tools` lets a person decide an `ask` from the current controller's private terminal. It shows the registered tool identity, revision, and exact arguments. Use `next` for long arguments; a resize restarts inspection. Type the shown `allow ID` only on the last page, or `deny ID` at any point; the decision applies only to that invocation. The terminal must be interactive. This flag does not grant a permission to future calls, switch controllers, or work with raw/transcript output. Ordinary noninteractive runs cannot approve an `ask`.

For `norte tui`, set `"interactive_tool_review": true` in the client's `cli.json` (default: false). Connect as an authenticated controller over HTTPS or loopback HTTP. In the private page, use Page Down for remaining arguments, F9 or Esc to deny, or F8 followed by F10 to allow once. Leaving the page or losing terminal focus cannot grant permission. Observers receive no private review page; an explicit takeover does not inherit the old controller's approval channel. Reattach without takeover to request a new one. Do not share or record the terminal while it displays private arguments.

Ordinary live frames, replay and history show that a tool was called, without its structured arguments or pre-edit source. This is not blanket confidentiality: a tool result, assistant reply, or user message may independently contain the same information. The model's durable context retains the original call for correct continuation.
