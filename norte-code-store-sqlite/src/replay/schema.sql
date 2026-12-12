CREATE TABLE IF NOT EXISTS replay_frames (
    session_id TEXT NOT NULL,
    seq INTEGER,
    frame TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_replay_frames_session ON replay_frames(session_id, seq);
CREATE INDEX IF NOT EXISTS idx_replay_frames_arrival ON replay_frames(session_id);
-- Find the first sequenced arrival without reading unsequenced session prefixes.
CREATE INDEX IF NOT EXISTS idx_replay_frames_sequenced_arrival
    ON replay_frames(session_id) WHERE seq IS NOT NULL;
CREATE TABLE IF NOT EXISTS replay_usage (
    session_id TEXT PRIMARY KEY,
    bytes INTEGER NOT NULL CHECK (bytes >= 0)
);
CREATE TRIGGER IF NOT EXISTS replay_usage_insert AFTER INSERT ON replay_frames BEGIN
    -- Seed a pre-existing session once; the scalar aggregate is not run for a known session.
    INSERT INTO replay_usage
    SELECT NEW.session_id, (
        SELECT coalesce(sum(length(CAST(frame AS BLOB))), 0) FROM replay_frames
        WHERE session_id = NEW.session_id AND rowid != NEW.rowid
    ) WHERE NOT EXISTS (SELECT 1 FROM replay_usage WHERE session_id = NEW.session_id);
    UPDATE replay_usage SET bytes = bytes + length(CAST(NEW.frame AS BLOB))
        WHERE session_id = NEW.session_id;
END;
CREATE TRIGGER IF NOT EXISTS replay_usage_delete AFTER DELETE ON replay_frames BEGIN
    UPDATE replay_usage SET bytes = bytes - length(CAST(OLD.frame AS BLOB))
        WHERE session_id = OLD.session_id;
    DELETE FROM replay_usage WHERE session_id = OLD.session_id AND bytes = 0;
END;
