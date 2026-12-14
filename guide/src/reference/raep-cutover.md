# RAEP 2 cutover acceptance

This is a migration checklist, not a claim of parity. The candidate has one
configured daemon and a headless CLI using the shared RAEP 2 client. RAEP 2 owns transport,
correlation, attachments, delivery, and ACKs. The existing Norte Code
runtime still decides what may execute. RAEP 1 is not a fallback.

## Operations to carry forward

| Product boundary | RAEP 2 surface | Acceptance still required |
| --- | --- | --- |
| Discover agents and select sessions | Discover returns authorized references; Resource reads the attached session | Own-session filtering, an empty account, explicit capacity errors, and no implicit session creation |
| Create, attach, submit, and cancel | Standard requests and execution observations | Atomic root, owner and creation receipt; authenticated controller fencing; exact retry, restart, cancellation, and no duplicate inference |
| Close and manage sessions | Close for the protocol lifecycle; versioned product operations for rename, fork, archive, delete, import and export | Preserve history and ownership. Closing a binding does not authorize deletion. A headless temporary prompt must not silently create persistent data |
| Read transcript and state | Typed history Invoke on an authorized attachment; correlated events | Whole-turn paging, exclusive cursors, gaps, usage, and typed tool lifecycle. Do not treat an empty response as a replay gap |
| Tools, media, and approvals | Standard events, interaction responses, Presentation and ContentTransfer as supported | Retain grants, redactions, exact interaction identity, revocation, private choices, and cancellation. Advertising a capability is not authorization |
| Configure execution and observe work | Versioned product operations over Invoke | Model and reasoning controls, steering where supported, context projection and compaction, jobs and delegation, costs and telemetry |
| Manage host and plugins | Local operator commands for local configuration and secrets; negotiated, authorized Invoke when the product supports remote administration | Catalogue, providers, MCP and skills; plugin install, update, enable, remove, command, widgets and tickets; explicit authority for each action |

The previous TUI is outside this candidate. Preserve client-neutral
representation contracts; UI parity is not a release gate.

Only register an operation when the host implements its complete authorization
and effect contract. Do not tunnel old commands through Submit. Do not add an
HTTP copy of the previous protocol.

## Data and release gates

- Verify that the workspace lock resolves only the approved RAEP 2 revision
  with `python3 tools/architecture_check.py --raep2-only`. This is a dependency
  gate, not a substitute for compiling all consumers.
- Verify creation, replay, restart, ambiguous effects and owner isolation
  against actual SQLite fixtures. Preserve existing graph, directory and
  history. Do not reinterpret old transport ACKs as new positions. Test the
  explicit adoption of a **copy**, never migrate a user's database on startup.
  A backend that cannot provide the required durable guarantees must not
  advertise them.
- Exercise the real default daemon and headless CLI, including role changes and
  reconnect. Only acknowledge events after applying them. An ACK cursor does
  not reconstruct partially applied message state.
- Port the existing plugin fixtures and operational acceptance assertions
  to the shared client. Keep the fake provider, process isolation, and
  behavior checks; the old RAEP framing is not the behavior under test.
- Rebuild native plugin fixtures at the current ABI. Test rejections of old
  versions, retired generations, missing grants, and stale private actions.
- Require successful workspace compilation, lint, relevant no-default and
  browser checks, and the end-to-end acceptance gates before declaring the
  cutover complete.
