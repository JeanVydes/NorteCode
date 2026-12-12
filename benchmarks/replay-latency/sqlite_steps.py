#!/usr/bin/env python3
"""Count SQLite VM instructions, not wall time or disk IO. Own DB, candidate schema and backend SQL."""
import argparse
from contextlib import closing, ExitStack
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory

from terminal import ROOT, Replay, Runtime, digest


def counted(conn, query, args):
    count = 0
    def tick():
        nonlocal count
        count += 1
        return 0
    conn.set_progress_handler(tick, 1)
    try:
        rows = conn.execute(query, args).fetchall()
    finally:
        conn.set_progress_handler(None, 0)
    return rows, count


def run(binary):
    queries = {key: ROOT / 'norte-code-store-sqlite/src/replay' / (key + '.sql')
               for key in ('append', 'evict', 'window')}
    sql = {k:p.read_text() for k,p in queries.items()}
    print(json.dumps(dict(binary_sha256=digest(binary), runner_sha256=digest(Path(__file__)),
                          sql_sha256={k:digest(v) for k,v in queries.items()}, sqlite=sqlite3.sqlite_version,
                          scope='Python SQLite VM on a real service-created schema; not server elapsed time')))
    with TemporaryDirectory(prefix='norte-replay-vm-') as tmp, ExitStack() as stack:
        root = Path(tmp)
        replay = Replay()
        stack.callback(replay.server_close)
        stack.callback(replay.shutdown)
        rt = Runtime(str(binary), root, 'sqlite', replay, 'fixture.txt', 'unused')
        stack.callback(rt.stop)
        rt.start()
        session = rt.api('sessions', {'agent_id':'norte-code','title':'schema fixture'})['session_id']
        assert rt.cli('--session-id', session, '--timeout', '8', '-p', 'BENCH_PLAIN') == 'bench-ok'
        rt.stop()
        db = stack.enter_context(closing(sqlite3.connect(root / 'store/norte-code/sessions.db')))
        template = json.loads(db.execute("SELECT frame FROM replay_frames WHERE session_id=? "
                                         "AND json_extract(frame,'$.type')='TOKEN_DELTA' LIMIT 1", (session,)).fetchone()[0])
        def record(s, seq):
            return s, seq, json.dumps(dict(template, session_id=s, seq=seq), separators=(',',':'))

        for width in (1, 3):
            for depth in (64, 512, 4096):
                sessions = [f'fixture-{width}-{depth}-{i}' for i in range(width)]
                target = sessions[0]
                # Write each session in interleaved arrival order. The journal service is stopped.
                with db:
                    db.executemany(sql['append'], (record(s,n) for n in range(1,depth+1) for s in sessions))
                    before, = db.execute('SELECT bytes FROM replay_usage WHERE session_id=?',(target,)).fetchone()
                    logical, = db.execute('SELECT sum(length(CAST(frame AS BLOB))) FROM replay_frames '
                                          'WHERE session_id=?',(target,)).fetchone()
                    assert before == logical
                    _, insert = counted(db,sql['append'],record(target,depth+1))
                    _, no_trim = counted(db,sql['evict'],(target,1<<30))
                    evictions = []
                    while True:
                        prior = db.total_changes
                        _, steps = counted(db,sql['evict'],(target,before))
                        if db.total_changes == prior:
                            break
                        evictions.append(steps)
                        if len(evictions) > 3:
                            raise RuntimeError('unexpected variable-size eviction count')
                    assert evictions
                    actual, = db.execute('SELECT count(*) FROM replay_frames WHERE session_id=?',(target,)).fetchone()
                    assert actual == depth + 1 - len(evictions)
                    for place in ('middle','tail'):
                        cursor = depth//2 if place=='middle' else depth-1
                        rows, lookup = counted(db,sql['window'],(target,cursor,2))
                        assert [json.loads(frame)['seq'] for _,frame in rows] == [cursor+1,cursor+2]
                        plan = [r[-1] for r in db.execute('EXPLAIN QUERY PLAN '+sql['window'],(target,cursor,2))]
                        print(json.dumps(dict(other_sessions=width-1,retained_before=depth,cursor=place,
                                              insert_vm_steps=insert,no_eviction_check_vm_steps=no_trim,
                                              evictions_vm_steps=evictions,window_vm_steps=lookup,
                                              window_rows=len(rows),window_plan=plan)),flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',required=True,type=Path)
    run(parser.parse_args().binary.resolve(strict=True))
