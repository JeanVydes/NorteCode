# Plans

The `plan` tool saves Markdown proposals for the current session. Open them
from `/plans` to see the content, status and revision. When a proposal needs a
decision, the model asks in chat and ends the turn; your reply starts a
regular turn in the same session.

| Action | What it does |
| --- | --- |
| `propose` | Save a new plan as pending. |
| `revise` | Replace a plan, raise its revision and return it to pending. |
| `list` | List saved plans and their metadata. |
| `get` | Read an entire plan. |
| `set_status` | Mark a plan pending or canceled. |
| `delete` | Remove a plan. |

Each plan is Markdown with YAML front matter in the session's `plans`
directory. A plan records proposed work: tools do not need one to run.
