# Terminal interface

## RAEP 2 cutover ledger (PR #39)

**Not release evidence.** Both the managed CLI and standalone executable select
a session through `norte_code_client::prompt` and call `run_prompt`. Only the
CLI coordinates service lifetime. The old background launcher is not called by
either entry point; its remaining product dependencies block a full build.
The rows below qualify the interaction requirements that follow.

| Surface | Current boundary | Acceptance still required |
| --- | --- | --- |
| Text, tabs and history | One `ExistingTextSession` per tab. Apply a settled answer before issuing the receipt. Use the dialogue's confirmed position on subsequent observations, and the host's separate opaque page cursor. | Run the real two-prompt PTY and verify exactly two provider requests, persisted answers, a parked tab and a non-advancing cursor rejection. |
| Cancellation | Ctrl+C copies a selection first. Otherwise a focused chat may signal the active submission once. Closing a tab is not cancellation. Only a correlated outcome can report cancellation. | Exercise cancellation versus success, refusal and lost authority; no second submit, no guessed turn ID, no implicit control on reconnect. |
| Status and cost | Explicit refresh on an open tab reads status-only jobs and session usage. Partial counts are lower bounds; absent prices are unknown. | Check two sessions with different prices and missing prices. This is neither fleet telemetry nor job output. |
| Controller and review | Blocked. A rendered page, observation, UI role or locally selected answer cannot confer a live lease. | Require server authorization and revocation before reads and decisions. Check denial after expiry, focus change, reassignment, disconnect and duplicate ticket use. |
| Product operations | Blocked until their typed host/client bindings exist. This includes catalog and model changes, session mutation, attachments, steer/detach, child activity, global reporting, plugin management and actions, private widgets, settings and credentials. | Exercise each with an authorized and a denied principal. Never report a queued UI intent as remote success. |

## Interaction requirements (not a parity claim)

Norte Code is a client of the session host. It can offer a command, but it does not grant a controller lease or decide that a cancellation succeeded. An observer can read the conversation. Only the host-confirmed controller can submit, cancel or detach a running call. A sessionless draft is the exception: the host creates its first session on send; the queued prompt waits for the new attachment snapshot.

| Interaction | State owner | What the terminal promises |
| --- | --- | --- |
| Take control (Alt+C or the button) | Session attachment | One pending request. Show “requesting” until the host confirms. Revocations are addressed to a client ID. |
| Cancel (Esc or Ctrl+C) or detach (Ctrl+G) | Running turn | Keep the active turn ID until the host reports completion. Queued input does not replace it. An unnumbered legacy stop cannot distinguish a delayed stop from the current turn. |
| Switch sessions | Session registry and parked workspace | Keep each draft, cursor, pending read and reading position. Responses for a background tab must not replace the visible conversation. |
| Fetch earlier messages (PgUp or scrolling) | Transcript pager | One in-flight ticket per view. Prefer the host's exclusive cursor; only fall back to a numbered raw item for an older host. Failure permits retry. A confirmed end suppresses further requests. |
| Return to live history (Ctrl+End) | Transcript | Return to the live conversation without a provider action, including output received while reading. |

The history client transports pages. The pager tracks request identity, failure and cursor progression. Event folding applies a response to the named session. The host, not a screen coordinate, owns the turn boundary. A page is ordered oldest first; all messages in its boundary turn belong on the same side of the cursor.

## Reading long conversations

Pagination fetches missing data. Virtualization draws only the visible part of data already present. Ordinary prepends keep the current line anchored at its actual width and theme. Above the live window's retention limit, the reader holds one historical page plus small cursor bookmarks. Live turns continue in their own window. A single large boundary turn may exceed the target page size so sibling messages are not lost.

The viewport indexes item ends in logical rows, not 16-bit screen coordinates. Painting and hit-testing use the same visible range. Streamed changes invalidate Markdown from the first changed item; a resize or theme change invalidates the entire layout. Partial user/assistant messages paint slices of cached lines instead of allocating a terminal buffer for preceding lines.

Rendering remains demand-driven. No repaint timer was added for history or controller feedback. Polling intervals, terminal writes and FPS are different measurements; a quiet terminal is expected to draw very few frames.

## Layout and text

A side rail parks below 60 columns and returns to the selected side when space permits. Short top/bottom layouts reserve transcript rows before allocating rail height. Frame bands allocate from the remaining rectangle. Read-only mode preserves the draft and displays the takeover shortcut.

Markdown maps links to painted cell columns after wrapping. Explicit line breaks remain visible even when their preceding line exceeds the viewport width. Fenced code preserves indentation and tabs. Tables keep their responsive layout.

## Frame and input contracts

The pinned terminalui revision supplies painted-node pointer hits, wide-history scroll rail geometry and timer demand. A wheel uses the topmost painted chat/rail branch; drag and modal capture have explicit dispatch. A thumb drag keeps the cell originally grabbed. Hidden job indicators do not request repaint. Fades wake only through their last visible transition; resize discards geometry cached for the old buffer. A static focused input can still animate if its configured caret or welcome animation is visible.

A submitted row is labelled with its own local request ticket, not the previously active turn. An authoritative numeric RPC receipt enables its fork/rewind actions; unknown/opaque receipts stay non-actionable. Later SSE broadcasts do not accidentally authorize somebody else's row. Confirmed rewinds replace stale local history; observers cannot rewind a shared session.

## Offline checks

    cargo test --locked --offline -p norte-code-tui --lib
    cargo test --locked --offline -p norte-code-tui --lib benchmark_streaming_history_frames -- --ignored --nocapture
    python3 norte-code-tui/tests/pty_smoke.py /absolute/path/to/norte tui

The first command exercises state, keyboard, workspace, viewport, Markdown and buffer cases. The opt-in rendering comparison uses 800 history turns and 40 streaming updates with full versus incremental invalidation in the same binary, and checks identical output. It does not measure terminal FPS. The PTY smoke test uses a temporary HOME and a reserved, non-listening loopback endpoint. It exercises real keyboard input, resizes, idle output and clean exit without using a live service.
