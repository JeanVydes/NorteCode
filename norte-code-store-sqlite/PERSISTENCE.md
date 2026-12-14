# Session storage at the protocol cutover

The graph, logical directory, owner index, costs, requests, effects, jobs and
blobs are application data. They are not wire history. No operation here drops
old replay tables, rewrites old files, translates frame sequences into RAEP 2
positions or treats an old ACK as proof of a completed effect. Old cursors
must not be sent to a new stream.

## New SQLite deployment

The host supplies a stable, empty private directory and calls `create_for_host`
on a new database path. The cooperative exclusive lock and new file are
created without replacement; no adjacent upload database is imported.
Initialize the fenced journal with `SESSION_JOURNAL_POLICY`. On subsequent
starts use `reopen_for_host` and validate that same journal profile. Refuse
unresolved work pending reconciliation. Never fall back to provisioning.
A crash during setup can leave an incomplete root; do not adopt it by guessing.

Before allowing creation, call `verify_session_creation`. Attach/Create precedes
the existence of a session journal: server bootstrap receipts are process-local.
The `session_creations_v1` table therefore binds the exact
(issuer, profile, invocation) to a 32-byte fingerprint and logical key, in the
same transaction as the initial graph, directory row and owner. This is not
a per-turn ledger. Deletion leaves a charged tombstone. There is no
automatic expiration. Exact retries are checked before admission within the
same immediate transaction; a full store still resolves live identities,
rejects changed fingerprints and never recreates deleted sessions.

### Local creation budgets

The default lifetime budgets are 16,384 receipts per issuer across profiles
and 65,536 across the database. These are local resource limits, **not**
the protocol's idempotency window or a count of active sessions. Check
`SELECT issuer, count(*) FROM session_creations_v1 GROUP BY issuer` and free
disk space on an offline copy. To change budgets, the embedding host passes
`SessionCreationLimits::new(per_issuer, total)` to
`store.with_session_creation_limits` after checking for `None`, on each open
before sharing the store. Require 1 ≤ per issuer ≤ total ≤ 1,000,000. Each new
admission scans at most the configured offsets (issuer primary-key prefix
and overall); these are record limits, not disk reservations. Lowering quotas
preserves existing receipts. At capacity, only new creates in the affected
scope fail. Raise the affected budget on restart after reviewing space.
At the hard ceiling further creation requires a reviewed storage policy change,
not truncation, recycling invocation IDs or removing tombstones.

A receipt is not an authorization grant, proof that a
worker ran, or a replacement for the host's current policy check.

## Existing installations

Ordinary startup must not run the low-level `open` or `open_for_host` migration
helpers on an unknown database. Keep the original untouched. An operator may
review an offline, consistent SQLite backup (including committed WAL state).
For a known, current-format, pre-journal **copy** with an existing ownership
lock, use `reopen_for_host` for non-migrating schema checks. Check provenance,
graph and directory consistency, owner per session, workspace, compatible
profiles and pending effects/jobs before approving any write. Missing owners,
unresolved work, unsupported formats, suspected lost journal state or pending
asset migrations require separate reconciliation. Never invent owners or
adopt merely because a marker is absent.

Only after explicit approval may an offline embedding call
`SqliteStore::adopt_pre_journal_copy(copy_path)`. This opens the existing
copy exclusively, refuses partial journal or receipt namespaces and checks
for missing graph rows, profiles, missing or orphaned owners. It installs
empty creation receipts, journal schema, policy and marker in one transaction.
Old sessions retain their identities and remain subject to authorization.
Reopen and verify as above before serving. No historical invocation or cursor
is imported. The API cannot establish that a path is a backup, prove all
effects settled or authorize a profile. There is no automatic upgrade command.
The separate low-level `initialize_session_journal` alone does **not** install
receipts on historical roots. Never try either path as a recovery fallback.

Memory is volatile. JSONL retains domain files, but neither implements atomic
graph-plus-owner creation or the SQLite journal. Neither is a durable daemon
fallback. Exclusive locks do not protect against old binaries or direct
database writers; SQLite may manage its own sidecars even during validation.
