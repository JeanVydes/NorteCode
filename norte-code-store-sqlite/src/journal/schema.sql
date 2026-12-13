-- The allocator belongs to the database, not to a stream or a live lease.
-- Big-endian blobs preserve unsigned ordering and the entire u64 domain.
CREATE TABLE IF NOT EXISTS raep_journal_generation (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    last_fence BLOB NOT NULL CHECK (length(last_fence) = 8)
) STRICT;
INSERT INTO raep_journal_generation VALUES (1, X'0000000000000000')
    ON CONFLICT (singleton) DO NOTHING;
CREATE TABLE IF NOT EXISTS raep_journal_leases (
    resource TEXT PRIMARY KEY,
    owner TEXT NOT NULL CHECK (length(CAST(owner AS BLOB)) BETWEEN 1 AND 512),
    fence BLOB NOT NULL UNIQUE CHECK (length(fence) = 8 AND fence > X'0000000000000000'),
    expires_at INTEGER NOT NULL
) STRICT;
-- Independent of lease lifetime, the host's ACL, its transcript and replay_frames.
CREATE TABLE IF NOT EXISTS raep_journal_heads (
    resource TEXT PRIMARY KEY,
    stream TEXT NOT NULL UNIQUE,
    high_water BLOB NOT NULL CHECK (length(high_water) = 8)
) STRICT;
