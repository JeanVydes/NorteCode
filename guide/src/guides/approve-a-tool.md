# Approve a tool

Rules decide whether a tool call runs, before anything happens. A deny wins
over an allow at the same scope, and a session rule overrides a global one. A
rule naming a tool that does not exist does nothing, and does not say so.

## Write rules

```text
/agent approve shell
/agent deny shell
/agent forget shell
```

`/agent` without arguments opens the overlay: every tool with its rule state
(`allow`, `deny` or `default`) and whether the rule is this session's or
global. `/agent --agent=NAME ...` edits another profile.

Global rules live in that agent's `approvals.allow` and `approvals.deny` in
`service.json`; session rules live with the session. An allow replaces a deny
for the same tool, which is how you revoke one.

Or write them directly:

```json
{
  "approvals": {
    "allow": ["read", "grep"],
    "deny": ["shell"]
  }
}
```

Validate with `norte service config validate`, then ask for a restart.

## What a denied call looks like

The call is refused before it runs. The model reads the reason like a failed
call and adapts; nothing waits on stdin and the turn carries on. The refusal
stays in the transcript, so a replay shows what the model saw.
