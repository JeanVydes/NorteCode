#!/usr/bin/env python3
"""Kill an isolated daemon after child inference starts, then retry the same claim once."""
import argparse
from contextlib import ExitStack, closing
import json
from pathlib import Path
import secrets
import sqlite3
from tempfile import TemporaryDirectory

from bookmark import SignedRuntime, digest, save
from child_messages import DONE, KEY, OWNER, READY, TASK, MessageReplay


class OrphanReplay(MessageReplay):
    def select_reply(self, payload, user, last):
        if payload['model'] == 'child-model':
            assert TASK in user
            with self.lock:
                self.child_received.append(user)
            self.child_started.set()
            assert self.release.wait(30), 'child fixture was not released after SIGKILL'
            return {'content': 'unused-child-answer'}, 'stop'
        self.steps += 1
        if self.steps == 6:
            assert last['role'] == 'tool', last
            self.results.append(last['content'])
        if self.steps in (1, 3, 6):
            return self.call(dict(operation='submit', profile='qa-child',
                                  task=TASK if self.steps != 6 else TASK + ' changed', notify_parent=False))
        if self.steps == 2:
            assert last['role'] == 'tool' and 'state=Running' in last['content'], last
            return {'content': READY}, 'stop'
        assert last['role'] == 'tool', last
        self.results.append(last['content'])
        if self.steps in (4, 5):
            return self.call(dict(operation='status' if self.steps == 4 else 'cancel'))
        assert self.steps == 7
        return {'content': DONE}, 'stop'


def run(binary):
    with TemporaryDirectory(prefix='norte-orphan-claim-') as tmp, ExitStack() as cleanup:
        replay = OrphanReplay()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), Path(tmp), 'sqlite', replay, 'unused.txt', 'fixture')
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        service = rt.config / 'service.json'
        cfg = json.loads(service.read_text())
        cfg['plugin_composition'] = {'bundled': [OWNER]}
        cfg['agents'][0].update(delegates=['qa-child'], max_iterations=8,
                                approvals={'allow': ['child_work']},
                                plugins={OWNER: {'capabilities': ['run_session_tool', 'supervise_jobs']}})
        cfg['agents'].append(dict(id='qa-child', name='Child', default_provider='fixture',
                                  default_model='child-model', max_iterations=2))
        save(service, cfg)
        models = rt.config / 'models.json'
        available = json.loads(models.read_text())
        available['models'].append(dict(available['models'][0], id='child-model'))
        save(models, available)
        cleanup.callback(rt.stop)
        cleanup.callback(replay.release.set)
        rt.start()
        parent = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'orphan witness'})['session_id']
        def turn(text):
            return rt.cli('--session-id', parent, '--timeout', '15', '-p', text)
        def record():
            db = rt.root / 'store' / 'norte-code' / 'sessions.db'
            with closing(sqlite3.connect(f'{db.as_uri()}?mode=ro', uri=True)) as conn:
                raw, = conn.execute('SELECT stats FROM logical_sessions WHERE key=?', (parent,)).fetchone()
            return json.loads(raw)['supervised_work'][OWNER][KEY]
        assert turn('BENCH_ORPHAN_SETUP') == READY
        assert replay.child_started.wait(10)
        before = record()
        assert before['call'] and before['fingerprint'] and before.get('terminal') is None
        rt.proc.kill()
        assert rt.proc.wait(timeout=4) == -9
        replay.release.set()
        rt.stop()
        rt.start()
        assert turn('BENCH_ORPHAN_RETRY_STATUS_CANCEL_CONFLICT') == DONE
        assert record() == before, 'a retry changed the original claim'
        assert len(rt.api(f'sessions/{parent}/children')['children']) == 1
        assert len(replay.child_received) == 1, 'ambiguous work was executed twice'
        assert len(replay.results) == 4, replay.results
        expected = ['delivery outcome indeterminate'] * 3 + ['invalid extension input']
        assert all(message in result for message, result in zip(expected, replay.results)), replay.results
        return dict(sha256=digest(binary), parent_requests=replay.steps,
                    child_requests=len(replay.child_received), observations=replay.results)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, required=True)
    print(json.dumps(run(parser.parse_args().binary.resolve(strict=True))))
