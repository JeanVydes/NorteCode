# Delegation

`spawn_agent` creates a child session for a configured agent. The parent
profile's `delegates` list is an allow-list; `subagent` selects its default
child profile, and `agent_id` can choose another allowed profile. The child
uses that profile's model, system prompt and disabled-tool policy. Its
conversation starts with the task only, unless `context_mode: "summary"` asks
for a bounded, redacted excerpt of the parent history.

Children have their own session id, history, tools and lifecycle. They can
spawn further children up to the host's maximum delegation depth. Child runs
use the parent's budget ledger; a separate reserved `budget_share` is not
implemented. Parent session `/allow` and `/deny` rules are inherited by each
child, alongside the child profile's disabled-tool list.

## Detached runs

With `detach: true`, `spawn_agent` returns a `job-N` while the child runs in a
background task. `manage_jobs` can inspect or stop the job. When it finishes,
the child result is recorded in the job and delivered to the parent as a
message. Detached jobs are runtime tasks, not crash-recoverable work.

## Messaging and lifecycle

`message_agent` can steer the current turn, queue a follow-up turn, or
interrupt the current turn before starting the follow-up. An idle child starts
a new turn when messaged. `wait_agent` waits for idle or terminal state;
`stop_agent` allows a grace period or cancels immediately. `list_agents` and
`inspect_agent` expose the child state and available session details. Its
`events` view returns bounded replayable message events from committed history,
not every transient server event.

The RAEP host advertises `X_NORTECODE_DELEGATION_BASIC` for the HTTP child
session list. `GET /raep/v1/sessions/{session_id}/children` returns the
parent's children and their typed runner state; the route enforces the same
principal boundary as the parent session.

`lifetime` accepts `turn` or `session`. A turn-lifetime child closes after its
first completed turn, except while it is waiting for a correlated answer from
its parent agent. Idle child sessions are archived after
`delegation.child_idle_ttl_s` seconds from their last attach or work interaction
(48 hours by default). Archiving preserves the transcript; attaching or sending
work to the child clears the archived state. Deleting a session deletes its
entire descendant tree, including child histories and their RAEP replay and
upload records. Shared session budgets are deliberate: all child usage is
charged to the parent's budget ledger.

Interactive per-call approval routing and client-tool access are not
implemented. Replaying a `spawn_agent` call with the same parent and
tool-call id reuses its recorded child and committed result; if that child is
still active, the replay is rejected instead of starting duplicate work.

`list_agents` also reports the agent profiles this session may spawn
(`delegates`), so a parent does not need to guess which `agent_id` values are
allowed. If it names an unallowed one anyway, the error names the allowed
list too.

## Handoff and takeover

`handoff_agent` is not advertised because this host cannot switch the active
agent in the middle of a turn. RAEP's `HANDOFF` frame is not supported.

Client `takeover` on attach and delegation takeover are separate operations.
The host accepts `DELEGATOR_CONTROL` suspend/release and holds messages while
suspended. Controller takeover on attach does not yet displace the existing
controller connection; its current tracking is session-wide rather than
connection-specific.
