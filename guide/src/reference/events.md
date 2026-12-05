# Events

Every server event the session stream can carry, and what a client does with it.
Most are informational: fold them and keep waiting. A few end the turn, and one
family needs a person or a delegator to act before work continues.

The blocking question is `ask_delegator`: a child that asks it ends its turn and
waits for a correlated `message_agent` answer, so nothing resumes it on its own.

## Turn boundaries: the turn is over

`TurnFinished` and `TurnStopped` end the turn. A client that is waiting for an
answer stops there; `TurnStopped` also carries the reason, and
`TURN_CANCELLED_REASON` marks a cancel rather than a failure.

## Needs an action

| Event | Who acts | What unblocks it |
| --- | --- | --- |
| `TurnPhase` with phase `awaiting_approval` | A person or a rule | The approval is a rule (`approvals.allow` or `/agent approve`), never a prompt, so the call is refused or allowed before it runs and nothing parks. |
| `SteerApplied` | Nobody | A queued message reached the turn. |
| `DelegatorStateChanged` | The parent | A child is suspended or released; while suspended, its messages are held. |
| `PluginMessageRejected` | Nobody | A plugin asked for a user-role message and the policy said no. |
| `Error` | The client | The request failed; read `code` and `message`, and `retryable`. |
| `ReasoningDowngraded` | Nobody | The model could not honour the requested reasoning; the turn runs with a weaker one. |

A `plan` proposal is not blocking either: the tool saves it as pending and the
turn goes on. Reading it with `/plans` and approving it is a person's choice,
and no tool waits for it.

## Informational

`SessionCreated`, `SessionList`, `SessionDeleted`, `SessionRenamed`,
`SessionForked`, `TurnStarted`, `TurnActive`, `InputAccepted`, `Delta`,
`MediaPartCompleted`, `ToolStarted`, `ToolOutput`, `ToolFinished`,
`PluginMessageInjected`, `RequestReconstructed`, `Committed`, `MessageReplayed`,
`SessionTodos`, `CompactionStarted`, `CompactionFinished`, `SessionStats`,
`CostUpdated`, `CostNotReported`, `Telemetry`, `TelemetryOverview`, `ToolList`,
`McpList`, `PluginList`, `PluginCommandCompleted`, `PluginProgress`,
`PluginChanged`, `JobList`, `JobsStopped`, `JobStarted`, `JobProgressDelta`,
`JobFinished`, `ModelChanged`, `ModelQueued`, `CatalogUpdated`, `SecretSaved`,
`SecretDeleted`, `CatalogDetail`, `PlanList`, `ModelList`, `SkillList`,
`SkillsUpdated`, `RetryScheduled`, `RetryStarted`, `SessionExportReady`,
`ImportResult`, `ChildSessionStarted`, `ChildSessionUpdated`, `HistoryPage`,
`HistoryRewound`, `OutputPartStarted`, `OutputPartFinished`.

## A child asking its parent

`ask_delegator` pushes a `question:<id>` steering message into the parent, with
origin `child_question`. The parent answers with `message_agent` and the exact
`reply_to_question_id`; a missing, stale or mismatched id is rejected, and a
child with a question already pending is told not to ask again. A child waiting
for that answer stays alive past its turn lifetime, which is why
`wait_agent` with `until: finished` does not return for it.
