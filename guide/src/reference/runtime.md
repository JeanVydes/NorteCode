# Runtime ownership

A host serves one runtime for a workspace and its configured agent profiles. A profile is not a separate process: it selects model settings, permissions, prompts and tool connections for its sessions. Use separate hosts when isolation requires different operating-system access. A session bound to an unavailable profile must not silently run with the default profile's authority.

The client identifies a session by its logical key. The engine identifies a conversation by a different ID. Compaction can replace the conversation while the logical key stays the same. The session registry updates both directions together and checks which conversation it is replacing. A directory record can restore session settings, history boundaries and accounting, but it cannot restore a live admission or cancellation token.

## Execution and delivery

Local and remote turns enter the same per-session coordinator. Admission covers preflight, execution and terminal publication. A watchdog targets the admission it cancelled, not whichever turn is active when it wakes. Terminal publication can be claimed only once. Manual compaction competes for the same admission as a user turn; threshold compaction runs within its owning turn.

RAEP keeps client request IDs, subscriptions, queued inputs, aliases and replay cursors. These are delivery state, not a second execution scheduler. A dropped connection need not mean the underlying turn has ended. A replay failure is not an acknowledgement of an event the client could not decode.

## Persistence and shutdown

Read the conversation graph, session directory, request ledger, effect log and upload ownership through their respective contracts. Usage from providers belongs in the durable request ledger, including explicitly unknown values. Operational measurements are not an independent source of billable requests or token counts.

Shutdown closes admission before draining. The runtime signals active owners, supervises background workers, and stops the host's queue and transport tasks. The in-process guarantee covers supervised tasks, not the fate of arbitrary external subprocess trees after a machine or provider failure. On restart the graph and directory must be reconciled; no persisted phase alone proves an execution is alive.
