# Protocol

The managed service and ordinary CLI/TUI use the legacy request/event
wire, described below. Its serde JSON frames use
`PROTOCOL_VERSION = 1` and `deny_unknown_fields`.

## Local RAEP 2 pilot

An opt-in Unix build with `local-raep2` can reopen an isolated,
operator-provisioned SQLite workspace and serve one existing session over
HTTP/SSE on loopback. It does not migrate or provision a workspace. See
the [pinned RAEP specification](https://github.com/JeanVydes/RAEP/blob/505060252811474e9490e0b8c0ae3f6f7fc41c4f/rfc.md)
for the wire contract. Use a separate data directory for the pilot. The
managed SQLite host refuses databases marked for a session journal before
running its schema or upload migrations. Older binaries do not provide
that check.

CLI and TUI share the RAEP client for text submission. The TUI keeps the last
locally applied position across sequential prompts in the same process.
It never treats the server's high-water mark as proof of processing or
resubmits after an unknown outcome. The position is not persisted across
processes: starting a new CLI or TUI against a session whose acknowledged
prefix is no longer retained can fail to attach. There is no fallback.

This pilot does not include session management, approvals, media, plugin
actions or production recovery of unfinished work. The managed service
and ordinary CLI/TUI still have the legacy behavior described below.

## Frames

```rust
pub struct ClientRequest {
    pub request_id: u64,        // chosen by the client, echoed on every answer
    pub kind: ClientRequestKind,
}

pub struct ServerEvent {
    pub request_id: u64,
    pub session: Option<SessionKey>,  // the session's stable key, when relevant
    pub kind: ServerEventKind,
}
```

## Requests

| Request | Purpose |
| --- | --- |
| `CreateSession { title }` | Create a logical session. |
| `ListSessions` | List known sessions. |
| `ForkSession { session, title }` | Copy a session's history. |
| `RenameSession { session, title }` | Rename a session. |
| `DeleteSession { session }` | Delete a session. |
| `SendMessage { session, text, attachments, reasoning, replay }` | Start a turn; creates a session when `session` is `None`. |
| `Steer { session, text, id }` | Queue a message for the next turn boundary. |
| `CancelTurn { session }` | Ask the running turn to stop. |
| `Resume { session }` | Continue a parked or interrupted session. |
| `SetModel { session, provider, model }` | Switch the model at a turn boundary. |
| `SetReasoning { session, scope, reasoning }` | Set reasoning for the session or one message. |
| `Compact { session }` | Compact now. |
| `StopJobs { session, id }` | Stop a session's background jobs (one, or all). |
| `DetachTurn { session }` | Stop waiting for the running call; it keeps running as a job. |
| `ListJobs { session }` | List a session's background jobs. |
| `ListModels` | List catalogue models. |
| `RefreshCatalog` | Re-read the catalogue files (nothing is fetched). |
| `ListSkills` | List installed skills. |
| `RefreshSkills` | Re-scan the skill roots. |
| `CostReport { session }` | Ledger totals, optionally for one session. |

`SetReasoning` validates against the session's current model; `session`
scope applies to every later turn, `message` to the next only. `Steer` and
`SetReasoning` emit no event of their own — an empty response is the
acknowledgement. `SetModel` answers `ModelChanged` immediately when idle,
or `ModelQueued` when busy (applied at the next turn boundary).

## Events

A turn normally emits `TurnStarted`, zero or more `Delta`s, `ToolStarted` /
`ToolFinished` around each call, `RequestReconstructed` per provider
request, `Committed`, then `TurnFinished`.

| Event | Purpose |
| --- | --- |
| `SessionCreated`, `SessionList`, `SessionDeleted`, `SessionRenamed`, `SessionForked` | Session lifecycle. |
| `TurnStarted`, `TurnFinished { phase, committed }` | Turn bounds. |
| `Delta { turn, delta }` | `text`, `reasoning` or `refusal` chunk. Append in arrival order. |
| `ToolStarted`, `ToolFinished`, `ToolOutput` | Tool activity, live output chunks, result, error, duration. |
| `RequestReconstructed` | Usage, reported cost, timing, cache, truncation, tools. |
| `Committed { version }` | A commit landed. |
| `MessageReplayed`, `SessionStats` | Resume prefix: past messages and accumulated usage. |
| `CompactionStarted`, `CompactionFinished` | Compaction progress, summary and new session id. |
| `CostUpdated`, `CostNotReported` | Ledger totals and unpriced requests. |
| `ModelChanged`, `ModelQueued` | Model switches (immediate or queued). |
| `SteerApplied { ids, messages }` | Steering messages that reached the in-flight request. |
| `TurnStopped { reason }` | The host ended the turn on purpose — a decision, not a failure. |
| `JobList`, `JobsStopped` | Background job listing and stop counts. |
| `CatalogUpdated`, `ModelList` | Catalogue refresh and model list. |
| `SkillList`, `SkillsUpdated` | Skill discovery and refresh. |
| `RetryScheduled` | A transient failure will be retried. |
| `Error` | A terminal failure. |

## Stability

New optional fields use `#[serde(default, skip_serializing_if =
"Option::is_none")]` so older clients keep working. A breaking shape change
bumps `PROTOCOL_VERSION`.
