# Plans

The `plan` tool saves Markdown proposals for the current session. Open them
from `/plans` to see the content, status and revision. If the model needs a
decision on a proposal, it can ask in chat and end the turn. Your reply starts
a regular turn in the same session.

| Action | What it does |
| --- | --- |
| `propose` | Save a new plan as pending. |
| `revise` | Replace an existing plan, increment its revision and return it to pending. |
| `list` | List saved plans and their metadata. |
| `get` | Read an entire plan. |
| `set_status` | Mark a plan pending or canceled. |
| `delete` | Remove a plan. |

Each plan is stored as Markdown with YAML front matter in the session's
`plans` directory. A plan is a record of proposed work. Tools do not require
an active plan to run.
