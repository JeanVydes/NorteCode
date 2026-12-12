WITH page AS (
                  SELECT seq, rowid, frame FROM replay_frames
                  WHERE session_id = ?1 AND seq > ?2 ORDER BY seq, rowid LIMIT ?3
             )
             SELECT head.first_seq, page.frame FROM (
                 SELECT (SELECT seq FROM replay_frames WHERE session_id = ?1
                     AND seq IS NOT NULL ORDER BY rowid LIMIT 1) AS first_seq
             ) head LEFT JOIN page ON TRUE ORDER BY page.seq, page.rowid
