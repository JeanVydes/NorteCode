# Protocol

The managed daemon and its clients use RAEP 2. The
[pinned RAEP specification](https://github.com/JeanVydes/RAEP/blob/505060252811474e9490e0b8c0ae3f6f7fc41c4f/rfc.md)
defines the wire. Norte Code does not run a second protocol beside it.
See the [cutover acceptance checklist](raep-cutover.md) for application
operations and tests that are still being migrated in the draft.

## Connection and execution

The daemon authenticates the bearer before granting access. Discover returns
the agents and session references visible to the caller, not an authorization
to control them. Attach creates or opens one session under the requested role.
The host verifies the attachment and target resource independently at each
operation. Use the same RAEP client in CLI and TUI.

Submit starts an execution only after host admission. Cancellation requests
cancellation of the named execution; only a terminal observation establishes
its outcome. A control request never inherits authority from a presented
ticket, tool identifier, resource name, or advertised capability.

## Observation and replay

Confirm an observation only after the application has applied it. ACK means
the client processed a contiguous prefix; it does not assert that the model
succeeded or that an external effect was committed. The server's high-water
mark is not a cursor the client has processed. A new process cannot recover
the state of a partially assembled message from its cursor alone.

Do not resend an input when the outcome is unknown. Reconnect to the
authorized stream from the last applied position; report an unavailable
prefix or unresolved work rather than inventing a new starting point.

## Application operations and data

Use standard RAEP operations where they exist. Product operations such as
bounded history reads use an exact versioned Invoke contract over an
authorized attachment. Discovery describes available operations; it does
not enable them or bypass host checks. Tool, interaction, presentation and
transfer data are exposed only according to the implemented capability and
the session's authorization.

The session graph, owner, persisted turn identities and work ledger are
Norte Code data, not old protocol frames. A protocol migration must not
delete that data or treat an old transport ACK as a new stream position.
