# Review a proposed summary in the terminal

**Blocked during the RAEP 2 migration.** This describes the required
controller workflow, not an available observer action. Do not send any review
data until the host and client support a live, revocable private lease.

Open the existing session as its authenticated controller with private interactive review enabled. Choose a public, eligible tool-result item ID from that session. In the composer, use:

    /plugin summary context-prepare <source-item-id> <total-token-limit> <output-token-limit>

`context-prepare` is the bundled example; the action identifies the installed owner. The command **only opens a review**. Check the item, owner, provider, model, remote origin and limits. The count request itself sends the selected result. A token limit is not a money limit.

Page through the private panel if needed. F8 arms it; F10 confirms once. Esc or F9 closes it without confirming. A disconnected or expired review cannot be resumed: open a fresh one. The host may hold the previous offer until its short deadline.

Success means the candidate was **queued**, not applied. No new permission is added to the profile. The review is unavailable to observers and in headless runs.
