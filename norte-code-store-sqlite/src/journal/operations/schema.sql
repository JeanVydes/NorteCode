-- One row per operation, including its eventual receipt.
CREATE TABLE IF NOT EXISTS raep_journal_operations (
    operation BLOB PRIMARY KEY,
    resource TEXT NOT NULL,
    fingerprint BLOB NOT NULL CHECK (length(fingerprint) = 32),
    phase TEXT NOT NULL CHECK (phase IN ('flight', 'uncertain', 'settled')),
    prepared BLOB,
    contract BLOB,
    interaction TEXT,
    outcome BLOB,
    recorded_at INTEGER,
    execution TEXT,
    checkpoint BLOB,
    CHECK ((prepared IS NOT NULL) + (contract IS NOT NULL) + (interaction IS NOT NULL) <= 1),
    CHECK ((execution IS NULL) = (checkpoint IS NULL)),
    CHECK (
        (phase = 'settled' AND outcome IS NOT NULL AND recorded_at IS NOT NULL
         AND prepared IS NULL AND contract IS NULL AND interaction IS NULL)
        OR
        (phase <> 'settled' AND outcome IS NULL AND recorded_at IS NULL AND execution IS NULL)
    )
) STRICT;
CREATE INDEX IF NOT EXISTS raep_journal_expiry
ON raep_journal_operations(resource, recorded_at);
CREATE UNIQUE INDEX IF NOT EXISTS raep_journal_pending
ON raep_journal_operations(resource, execution) WHERE execution IS NOT NULL;
CREATE INDEX IF NOT EXISTS raep_journal_unresolved
ON raep_journal_operations(resource) WHERE phase <> 'settled' OR execution IS NOT NULL;
CREATE TABLE IF NOT EXISTS raep_journal_interactions (
    resource TEXT PRIMARY KEY,
    ledger BLOB NOT NULL
) STRICT;
