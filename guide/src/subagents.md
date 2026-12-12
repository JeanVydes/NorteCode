# Delegation

`spawn_agent` creates a child session for a configured agent. The parent
profile's `delegates` list is an allow-list, `default_subagent_delegation`
picks the child profile when the call names none, and `agent_id` chooses
another allowed one. The child uses that profile's model, system prompt and
tool policy, and starts from the task alone unless `context_mode: "summary"`
asks for a bounded excerpt of the parent history.

Children have their own session, history and tools, and can spawn further
children up to `delegation.max_depth`. Parent `/allow` and `/deny` rules are
inherited.

## Working with a child

| Tool | What it does |
| --- | --- |
| `spawn_agent` | Start a child and run its task as a background job; answers with the job id and the child id. |
| `list_agents` | The children and their states, plus the profiles this session may spawn. |
| `inspect_agent` | One child's status, transcript, events or jobs. |
| `message_agent` | Steer the current turn, queue a follow-up, or interrupt and replace it. |
| `wait_agent` | Wait for a child to go idle or finish. |
| `stop_agent` | Ask it to stop, with a grace period, or kill it. |
| `delete_agent` | Delete a stopped child and its children. |

Every spawn is a background job: `wait_agent` waits for it, `manage_jobs`
lists, checks or stops it, and its result reaches the parent as a message
when it ends.

After a host restart, a session-scoped idle child can have accepted messages but no worker.
An authorized `message_agent` delivery reactivates them in FIFO order within the current
parent and service limits. If the queue is already full, the call returns
`CHILD_MESSAGE_QUEUE_FULL`: **the new message was not accepted**. The diagnostic says
when previously queued work is resuming. If current admission denies the restart,
the FIFO stays intact and nothing runs. Restarting the host alone does not start a worker.

## Lifetime

`lifetime` is `turn` (the child closes after its first completed turn) or
`session` (it stays available for more turns). An idle child is archived after
`delegation.child_idle_ttl_s` seconds (48 hours by default); archiving keeps
the transcript, and attaching or messaging it brings it back. Deleting a
session deletes its whole descendant tree.

A child waiting for an answer from its parent uses `ask_delegator`; the parent
answers with `message_agent` and the matching `reply_to_question_id`.
