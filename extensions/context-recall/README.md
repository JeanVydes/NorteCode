# Context recall

`context-recall <term>` is a selectable request-context policy for recovering
evidence from earlier tool outputs. It reads the public canonical source even
when a different plugin masked that source on previous model requests. Matching
tool observations contribute a short UTF-8 excerpt around the first exact
match. Other long eligible observations are masked. The latest turn, non-text,
unproven origins and provider-private context are never candidates. An absent
match performs no write. It needs the same three explicit grants as active
compaction, and cannot read another session or edit the transcript.

This is scoped evidence retrieval, not a global personal memory store or
a system/developer instruction generator. The source is data on its original
tool-result envelope, not privileged instructions.
