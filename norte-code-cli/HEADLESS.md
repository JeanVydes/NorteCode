# Headless prompts

With the service running, list its available agent IDs, then select one:

```sh
norte agents --json
norte -a reviewer -p 'Summarize the staged changes.'
norte -a reviewer -p - < review-task.txt
```

Use a disposable persona without registering another agent. Create a UTF-8 JSON
file containing only additional instructions, for example
`{"instructions":"Review for compatibility. Cite file paths."}`, then run:

```sh
norte -p 'Review this change.' -a reviewer --agent-file reviewer-persona.json
```

The instructions are user-level context sent to the configured model, not a new
system policy. The base agent still controls its model, tools and permissions.
The host holds the overlay only in the live session. It is not written to the
profile registry and is not restored after a restart. The CLI does not remove
the input file you supplied. Do not put secrets in it. Normal session messages,
tool activity and generated answers can be recorded; this is not private browsing.

The CLI deletes its disposable session on normal completion, errors or handled
cancellation. An abrupt client death or unavailable server can leave a session
behind. Session reuse and persistence are therefore not offered with
`--agent-file`. The file is capped at 64 KiB; decoded instructions at 16 KiB.
Piped prompts are UTF-8, at most 1 MiB.

By default stdout contains the answer. Use `--transcript` to read the session's
recorded items or `--raw --stream` for newline-separated protocol frames.
Prompt execution failures are JSON on stderr and yield a nonzero status.
`--timeout N` limits silence between events, not elapsed wall time.
