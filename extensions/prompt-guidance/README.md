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
