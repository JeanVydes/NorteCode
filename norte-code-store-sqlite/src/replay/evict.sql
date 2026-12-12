DELETE FROM replay_frames WHERE rowid = CASE
                    WHEN EXISTS (SELECT 1 FROM replay_usage WHERE session_id = ?1 AND bytes > ?2)
                    THEN (SELECT rowid FROM replay_frames WHERE session_id = ?1 ORDER BY rowid LIMIT 1)
                 END
