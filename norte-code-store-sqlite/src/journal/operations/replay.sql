-- Disposable journal fixture. A head owns its retained suffix, not the lease.
CREATE TABLE IF NOT EXISTS raep_journal_entries (
    resource TEXT NOT NULL REFERENCES raep_journal_heads(resource) ON DELETE CASCADE,
    seq BLOB NOT NULL CHECK (length(seq) = 8 AND seq > X'0000000000000000'),
    envelope BLOB NOT NULL,
    operation BLOB,
    cursor TEXT,
    PRIMARY KEY (resource, seq)
) STRICT, WITHOUT ROWID;
