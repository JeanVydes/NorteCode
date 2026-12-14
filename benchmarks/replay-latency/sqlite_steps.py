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


def plan(db, statement, params):
    return [r[-1] for r in db.execute('EXPLAIN QUERY PLAN ' + statement, params)]


def run(binary, apply_checkout_schema=False):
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
        if apply_checkout_schema:
            # Allows a pre-index binary to supply a genuine file/turn while measuring the
            # exact idempotent production migration, not a hand-authored substitute.
            schema_path = ROOT / 'norte-code-store-sqlite/src/replay/schema.sql'
            db.executescript(schema_path.read_text())
            print(json.dumps(dict(applied_checkout_replay_ddl=True,source_sha256=digest(schema_path))))
        bounded_prefix = []
        template = json.loads(db.execute("SELECT frame FROM replay_frames WHERE session_id=? "
                                         "AND json_extract(frame,'$.type')='TOKEN_DELTA' LIMIT 1", (session,)).fetchone()[0])
        print(json.dumps(dict(replay_schema=[list(r) for r in db.execute(
            "SELECT type, name, sql FROM sqlite_schema WHERE tbl_name IN ('replay_frames','replay_usage') ORDER BY name"
        )])))
        series = []
        for op in ('append','evict','window'):
            params = {'append':('probe',1,'{}'),'evict':('probe',1),'window':('probe',1,2)}[op]
            print(json.dumps(dict(operation=op,plan=plan(db,sql[op],params))))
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
                        query_plan = plan(db,sql['window'],(target,cursor,2))
                        assert any('idx_replay_frames_session' in step and 'seq>?' in step for step in query_plan)
                        series.append((insert,no_trim,*evictions[:1],lookup))
                        assert all(step == rows[0][0] for step,_ in rows)
                        assert rows[0][0] == 1 + len(evictions)
                        assert db.execute('SELECT bytes FROM replay_usage WHERE session_id=?',(target,)).fetchone()[0] == db.execute(
                            'SELECT sum(length(CAST(frame AS BLOB))) FROM replay_frames WHERE session_id=?',(target,)).fetchone()[0]
                        print(json.dumps(dict(interleaved_companions=width-1,retained_before=depth,cursor=place,
                                              insert_vm_steps=insert,no_eviction_check_vm_steps=no_trim,
                                              evictions_vm_steps=evictions,window_vm_steps=lookup,
                                              window_rows=len(rows),window_plan=query_plan)),flush=True)

                    if width > 1:
                        peer = sessions[-1]
                        head = db.execute(sql['window'],(peer,0,2)).fetchall()
                        assert [json.loads(r[1])['seq'] for r in head] == [1,2]
                    for limit in (1,8,32):
                        page, steps = counted(db,sql['window'],(target,depth//2,limit))
                        assert [json.loads(row[1])['seq'] for row in page] == list(range(depth//2+1,depth//2+limit+1))
                        print(json.dumps(dict(operation='fixed_page',retained=depth,limit=limit,
                                              rows=len(page),vm_steps=steps,interleaved_companions=width-1)))
        # Session-byte accounting can legitimately scan on first write following migration.
        # Likewise an arrival-index search could hide a linear scan over unsequenced frames.
        for depth in (64,512,4096):
            session = f'nullable-{depth}'
            peer = f'ordered-{depth}'
            db.executemany(sql['append'], (row for i in range(depth) for row in
                                           (record(session,None),record(peer,i+1))))
            for seq in (5,2):
                db.execute(sql['append'], record(session,seq))
            rows, null_steps = counted(db,sql['window'],(session,0,2))
            assert [r[0] for r in rows] == [5,5]
            assert [json.loads(r[1])['seq'] for r in rows] == [2,5]
            assert [json.loads(r[1])['seq'] for r in db.execute(sql['window'],(peer,depth-2,2))] == [depth-1,depth]
            bounded_prefix.append(null_steps)
            # Simulate the production trigger's explicitly supported pre-accounting state.
            db.execute('DELETE FROM replay_usage WHERE session_id=?',(session,))
            _, migration_steps = counted(db,sql['append'],record(session,3))
            _, next_steps = counted(db,sql['append'],record(session,4))
            print(json.dumps(dict(unsequenced_prefix=depth,window_vm_steps=null_steps,
                                  first_migration_write_vm_steps=migration_steps,next_write_vm_steps=next_steps)))
        # VM step count, not an assertion about wall time, IO or balanced-tree comparisons.
        assert max(bounded_prefix) <= 2*min(bounded_prefix), ('linear scan of unsequenced prefix', bounded_prefix)
        for col in zip(*series):
            assert max(col) <= 2*min(col), ('work grew with retained history', col)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',required=True,type=Path)
    parser.add_argument('--apply-checkout-schema',action='store_true',
                        help='explicitly apply checkout replay DDL to the private stopped-service DB (e.g., an upgrade)')
    args = parser.parse_args()
    run(args.binary.resolve(strict=True), args.apply_checkout_schema)
