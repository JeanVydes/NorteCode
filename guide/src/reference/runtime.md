# Runtime ownership

A host serves one runtime for a workspace and its configured agent profiles. A profile is not a separate process: it selects model settings, permissions, prompts and tool connections for its sessions. Use separate hosts when isolation requires different operating-system access. A session bound to an unavailable profile must not silently run with the default profile's authority.

The client identifies a session by its logical key. The engine identifies a conversation by a different ID. Compaction can replace the conversation while the logical key stays the same. The session registry updates both directions together and checks which conversation it is replacing. A directory record can restore session settings, history boundaries and accounting, but it cannot restore a live admission or cancellation token.

## Execution and delivery

Local and remote turns enter the same per-session coordinator. Admission covers preflight, execution and terminal publication. A watchdog targets the admission it cancelled, not whichever turn is active when it wakes. Terminal publication can be claimed only once. Manual compaction competes for the same admission as a user turn; threshold compaction runs within its owning turn.

RAEP keeps client request IDs, subscriptions, queued inputs, aliases and replay cursors. These are delivery state, not a second execution scheduler. A dropped connection need not mean the underlying turn has ended. A replay failure is not an acknowledgement of an event the client could not decode.

## Persistence and shutdown

Read the conversation graph, session directory, request ledger, effect log and upload ownership through their respective contracts. Usage from providers belongs in the durable request ledger, including explicitly unknown values. Operational measurements are not an independent source of billable requests or token counts.

Shutdown closes admission before draining. The runtime signals active owners, supervises background workers, and stops the host's queue and transport tasks. The in-process guarantee covers supervised tasks, not the fate of arbitrary external subprocess trees after a machine or provider failure. On restart the graph and directory must be reconciled; no persisted phase alone proves an execution is alive.

## Transcript reads

Attaching returns a preview of at most 20 visible parts and 2 KiB of UTF-8 text per part. This is not the full transcript. A client fetches the newest `HISTORY_PAGE` with `HISTORY_GET`, then passes its `next` value back as `before_turn_id` until `has_more` is false. Active parts are identified by their stored node and part index, not their position on the current page.

The limit (1–100) targets a number of parts. A turn cursor cannot represent the middle of a turn, so a boundary turn is returned whole, even when that makes one page larger than the target. A host-injected message stays with the preceding turn without gaining a fabricated turn ID. The service builds an index of graph IDs; it does not load every old message body to render a preview or page. Indexing still scales with graph length, and a single very large turn can still make a large page.

## Opt-in bounded active-history pages

Existing callers of `HISTORY_GET` / `RestClient::history_before` receive whole
boundary turns and the original `turn_N` cursor. Nothing silently changes a
TUI or a legacy observer to item-sized pages.

New callers can explicitly send `{"pagination":"items_v2","limit":16}` to
the same authenticated, attached-session command, or use
`RestClient::history_window`. The result is a direct
`norte_code.history_window_v2` reply: its `ref` must match the request, its
session must match, and it has no replay sequence. It isn't broadcast or
written as a standard `HISTORY_PAGE`. Older servers that don't implement the
new request are not treated as having returned an empty page.

For `state:"page"`, complete items are oldest-first. Prepend each older page.
Echo its opaque `next` as `cursor` with `pagination:"items_v2"` on every
request; absent `next` is end of history. The bound is 1–100 items and 256
KiB of serialized JSON **payload**, including the cursor, not HTTP or envelope
bytes. The host may return fewer items to stay within the byte budget. A
cursor selects a node and visible part in the original logical session and
active graph; possession is not permission to read either. Ordinary appends
do not enter a walk already in progress. Rewind or compaction can invalidate
the walk: `stale_cursor` means restart from the newest page.

Use legacy history (or an authorized session export) for
`archived_history_unsupported` or `item_too_large`; neither is an empty page.
Rewound archive entries do not yet have durable node identities, and the host
doesn't silently cut off or fragment one oversized part. Stable fragment offsets
and an index supporting bounded backward seeks remain follow-ups. This first
version bounds the returned payload, **not** the number of ancestry IDs
loaded, storage reads for invisible nodes, temporary memory while projecting
a very large stored message, or traversal latency. See
`benchmarks/transcript-pagination/README.md` in the checkout for the workload.

## Terminal checkpoints and recovery

A named turn records its logical number in the session directory before execution. The engine owns committed messages; the directory owns the relation between a logical turn and its final conversation head. The single terminal publisher emits `TurnFinished` only after a directory save records that head, turn number and phase and clears the pending number. Usage telemetry and cost reporting are auxiliary: they may be incomplete without erasing committed messages.

If this save fails, the client receives an internal error and one correlated `TurnStopped` (RAEP `FAILED`), **not** an assurance that no effects or output occurred. Do not resend the prompt. Restore storage and reopen the service to repair and inspect history. Startup and subsequent exclusive admission reconcile a pending turn against the actual graph without invoking the model or repeating tools. Memory does not survive a process restart; SQLite and JSONL persist their graphs and directories.

A cancellation watchdog can stop delivery but cannot certify that a stalled runner stopped writing. It reports `CANCELLED` and leaves the checkpoint pending. Its runner retains exclusive admission until it exits; while it remains stuck the session is unavailable for another turn. After release (or restart), reconciliation uses the last stored head, which can include output written after cancellation was requested.

### Configuration and request boundaries

The service publishes a configuration revision only after it has parsed the
candidate files and resolved the declared default routes. Profiles, catalogue,
skills and mandatory tool policy are read from the same revision. If validation
fails, existing readers keep the complete prior revision. Concurrent edits are
not last-writer-wins: a stale candidate must be prepared again. Revision numbers
identify snapshots in one service process, not a cross-host timestamp.

A running provider request keeps the model and declarations it was offered. An
old tool call cannot be silently redirected to a newly registered executor
that happens to have the same name. The next model request, **including a
second request in the same tool loop**, resolves the effective session agent,
catalogue route, reasoning, output limit, extensions and available tools again.
Explicitly pinned models stay pinned. New sessions without an explicit choice
follow their profile default; records predating model-selection provenance
remain conservatively pinned. Stored child/legacy tool selections act as
ceilings, never as grants that override a new deny. Changed declarations or
models can reduce the provider's prompt-cache reuse.

Reloading a profile changes the declared system prompt for **new** sessions.
It does not rewrite the initial system node of an existing one. A trusted
embedding host can explicitly call `Service::apply_session_prompt` with the
session and reviewed configuration revision at an idle boundary. An idempotent
receipt identifies the prompt by content hash, sequence and turn boundary;
the text remains in the host blob store. Subsequent requests substitute that
prompt for the original initial system message, not as an additional prompt.
Old request digests and graph nodes remain unchanged. An unavailable blob is
an error, not permission to silently switch prompts. This method is not an
unauthenticated remote command.

### What a session can carry across a restart

The directory row records the content address of a session-local definition or
override. The host reopens the typed, versioned definition from its blob store
and resolves its registered authority again. A missing or unsupported binding
is a storage problem, not a request to run with the wider registered profile:
the host reserves that session's key and leaves its stored record untouched.
Other healthy sessions remain available. To recover the affected session,
restore its **matching directory and blob store**, then restart the host.
A fork inherits the source session's durable tool denials, but neither its
saved grants nor pending decisions. Memory-only
storage cannot survive a process restart. A portable export of a bound session
is refused until the export format can carry this provenance without widening
its authority.

Tool review and host configuration are different operations. The
[invocation review channel](../guides/approve-a-tool.md) can only list and
decide pending calls for its attached session. It cannot replace the system
prompt, change reusable permissions, or mutate the configured agents.
