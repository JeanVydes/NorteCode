# Approve a tool

Availability, policy and consent are separate. A disabled tool is not advertised.
An available tool under `ask` is advertised, but it cannot execute until a trusted
controller approves **that invocation**. A deny removes its declaration from the
next inference and refuses dispatch, including a response to an older tool list.

## Write rules

```text
/agent approve read
/agent deny read
/agent forget read
```

The rule panel changes durable session decisions or a named agent's configured
rules. Its existing “global” scope means **that registered agent's profile**,
not permission for every profile on the host. A session decision remains in its
session; restoring one does not restore a pending or already-consumed consent.

```json
{
  "approvals": {
    "allow": ["read"],
    "ask": ["edit"],
    "deny": ["shell"]
  }
}
```

Tool selection and explicit configuration/session denies take precedence over
any allow, even one written more recently. A configured ask then requires fresh
consent. An explicit allow or the existing implicit default applies only when
there is no deny or ask. Custom agent overlays can narrow, not widen, the base.
To remove a mandatory deny, change the rule at its source and reload. A change
to the published configuration takes effect for existing sessions.

Built-in grants accept legacy names. Plugin and MCP grants written through the
service bind the producer and a fingerprint of the declared contract, not just
the displayed name. An older bare deny or ask remains restrictive. A declaration
fingerprint is not attestation of the executable or a replacement for a sandbox.

## A single invocation

The trusted in-process host can subscribe with `Service::watch_approvals`, list
`pending_approvals` for the same session, and `resolve_approval` with the
verified controller principal. These are host methods, not tools an agent may
call. A network adapter must authorize the active controller for the **same
session** before it exposes any method or arguments. Do not log arguments.

From a real terminal, opt into private review on the same session stream:

```sh
norte -p 'Read the example file' --review-tools
```

With an authenticated host, the interactive controller sees the tool identity
and arguments and explicitly allows or denies the pending ID. Piped or
unattended input cannot opt in. A controller takeover or disconnect invalidates
the old private channel, including an answered grant not yet claimed by the
executor. Review data is returned only to that controller, never as a normal
session/reconnect event. Use an encrypted transport for a non-loopback host.

With no responder the call fails immediately; cancellation, a disconnected
responder, a policy revision change or a 60-second timeout withdraws a pending
request. The host bounds retained prompts to 256, each with at most 64 KiB of encoded arguments. A grant is single-use, bound to session, turn, call, registered tool,
parameters and policy revisions. The host rechecks policy at executor admission.
Already-running effects are not rolled back. This does not promise exactly-once
effects or a durable audit ledger. The tool result reports a refusal to the model.

## Mandatory boundaries and scope

The user service file can set `tool_policy.host`, for example
`{"only":["read","grep","edit"],"deny":["edit"]}`. The project file for the
**already-bound** workspace can set `tool_policy.workspace`, for example
`{"ask":["read"]}`. These are intersecting restrictions: an omitted `only`
adds no restriction; an empty `only` admits nothing. A project cannot supply
a host rule. A profile or custom binding cannot opt out of either boundary.

For an active turn, the trusted host can use `restrict_active_turn` to deny
or require fresh confirmation for a registered identity. An optional argument
digest narrows the rule to one exact parameter value. A parameter-specific rule
does not remove the whole declaration; it applies when the actual arguments
are known. The restriction expires with the original turn admission; an
operation already admitted is not rolled back. No session-wide, workspace-wide
or turn-wide permission is inferred from a one-time approval.

`Service::tool_rules` also exposes a typed evaluation (Allow/Ask/Deny, exact
source, static and dynamic revisions). The older wire `allowed` boolean and
scope are compatibility projections, not evidence of invocation consent.

## What observers see

The ordinary event stream, replay, and transcript show a tool's name, call identity and outcome, not its structured arguments, argument deltas, or pre-edit source. Old journal records are projected when read, without rewriting sequence numbers. Historical tool calls do not grant access to their original arguments. Only the current authorized controller with a private review channel can inspect the exact pending invocation. The model's internal conversation is not rewritten by this projection. Ordinary assistant text and tool results remain visible and may intentionally repeat input; this is not general-purpose secret filtering.
