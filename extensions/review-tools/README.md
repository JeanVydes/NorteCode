# Review tools

Select the shipped `review-tools` extension under `plugin_composition.bundled` and grant
`restrict_tools` only to the profiles that should use it. Installing or selecting the
extension grants no additional file, script, tool, network, or approval access.

Review profiles retain registered builtin `read`, `grep`, `skill` and `skill_resource` only
when admitted by the host. The `skill` interface can list, activate and deactivate
instructions; `skill_script` is not offered. A third-party function cannot inherit this
selection by claiming the same name. Ordinary host denials and confirmation are unaffected.
The same restriction is applied when constructing each request, before human review,
and again when a prepared tool call is claimed for dispatch.

Local acceptance: `python3 -B benchmarks/extensions/review_tools.py --binary /path/to/norte`.
The isolated loopback provider deliberately submits a hidden write. The control must
successfully write a temporary file; the review profile must refuse the identical effect
and still execute an allowed read. A separate profile explicitly denies that same read,
even though both the baseline allowlist and the extension retain it. After removing only
the extension and restarting, a new session of the review profile can write again, but
the host-denied read still fails. This tests removal across restart, not hot retirement.
No live API credentials or shell scripts are used.

For skills, grant `restrict_skills` in the same profile to intersect the discovered
catalogue with the review policy. A skill with any declared tool outside the review
surface is not listed and cannot be activated or opened via `skill_resource`.
Only declared tool names are passed to this callback, not paths or instruction bodies.
Without that separate grant, `restrict_tools` alone does not filter individual skills.
A declaration of no tools does not attest that the skill is safe or grant permission
to execute its instructions. This policy does not redact prior messages, saved prompt
text, or files accessible to other independently authorized tools.

Pass `--skills` to the driver to compare an actual skill listing, a permitted body
retrieval, and a denied direct activation under the same daemon.
