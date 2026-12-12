# Prompt guidance

Select the bundled `prompt-guidance` plugin and explicitly grant the effective
session profile its `contribute_prompt` capability. Neither installation alone
nor another plugin's grant enables it. The example asks for evidence and
uncertainty to be distinguished; the host does not know or special-case that
text. Other plugins can contribute their own literal `PluginManifest.prompt`.

Contributions are plain UTF-8, not templates or callbacks. Composition rejects
blank text, disallowed control characters, over 2048 bytes per fragment, or
over 8192 bytes across the registry. Among authorized owners the normal
dependency, operator priority and stable ID order applies.

When preparing a model request, the host prepends each fragment as a separate,
host-labeled text part to the first eligible plain user message. The label
carries the registry-verified owner; the actual user text follows. It skips signed, cited, mixed or
provider-origin messages. Without an eligible message it adds nothing. It
does not change system/developer instructions, canonical history, or cache
boundary indices. Every attempt starts from canonical inputs. A changed
profile/registry may change the effective prefix; stale contributions cannot
authorize a new provider request. A child uses its own effective profile.
This contribution does not provide access to any request or authorize tool
calls, model routing, file reads or plugin state.

## Conditional guidance

The independently selected `turn-guidance` example uses
`PluginManifest.turn_prompts` and requires the profile's `compose_turn_prompt`
capability, not `contribute_prompt`. Each entry maps a typed anchor to a
literal fragment. The host evaluates the conditions; no plugin callback can
inspect user text or tool arguments/results.

The current public anchors are the first eligible plain user input, its first
eligible follow-up, and the first eligible follow-up after ordinary tool work
since the preceding user message. All are relative to the **effective lineage
provided to the request**, not a global session counter. Each rule contributes
at most once in that lineage. Later requests retain the same anchor for old
rows; tool loops and retries cannot multiply a contribution. A deliberate
rewind or graph compaction may change which row is first eligible. The
original host instructions, canonical messages and cache indices are untouched.
Rules share the static validation budgets: 2 KiB per fragment, 8 KiB total.
The authorization is bound to the effective profile and active registry and
is rechecked by the host on actual model admission.
