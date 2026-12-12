#!/usr/bin/env python3
"""Drive supervised follow-up, retry and conflict through real CLI and child inference."""
import argparse
from contextlib import ExitStack, closing
import json
from pathlib import Path
import secrets
import sqlite3
from tempfile import TemporaryDirectory
import threading
import time

from bookmark import Replay, SignedRuntime, digest, save
from context_projection import sequential_controller

OWNER = 'session-orchestration'
KEY = 'fixture-work'
IDENTITY = 'fixture-message'
TASK = 'BENCH_CHILD_INITIAL'
MESSAGE = 'BENCH_CHILD_FOLLOWUP'
CONFLICT = 'BENCH_CHILD_CONFLICT'
ACCEPTED = 'Follow-up accepted.'
DENIED = 'operation not granted'
INVALID = 'invalid extension input'
READY = 'child-messages-parent-ready'
DONE = 'child-messages-parent-complete'
FIRST_REPLY = 'child-initial-complete'
NEXT_REPLY = 'child-followup-complete'


class MessageReplay(Replay):
    def __init__(self):
        self.child_started = threading.Event()
        self.child_received = []
        self.results = []
        self.steps = 0
        super().__init__()

    def select_reply(self, payload, user, last):
        if payload['model'] == 'child-model':
            with self.lock:
                self.child_received.append(user)
            if MESSAGE in user:
                return {'content': NEXT_REPLY}, 'stop'
            assert TASK in user
            self.child_started.set()
            return {'content': FIRST_REPLY}, 'stop'
        self.steps += 1
        if self.steps == 1:
            assert 'child_work' in {t['function']['name'] for t in payload['tools']}
            return self.call({'operation': 'submit', 'profile': 'qa-child',
                              'task': TASK, 'notify_parent': False})
        if self.steps == 2:
            assert last['role'] == 'tool'
            return {'content': READY}, 'stop'
        if self.steps in (4, 5, 6, 8):
            assert last['role'] == 'tool'
            self.results.append(str(last['content']))
        if self.steps in (3, 4, 5, 7):
            assert self.child_started.is_set(), 'child initial inference never began'
            text = CONFLICT if self.steps == 5 else MESSAGE
            return self.call({'operation': 'message', 'message_id': IDENTITY, 'text': text})
        assert self.steps in (6, 8), self.steps
        return {'content': DONE}, 'stop'

    def call(self, args):
        action = {'index': 0, 'id': f'child-call-{self.steps}', 'type': 'function',
                  'function': {'name': 'child_work', 'arguments': json.dumps(dict(args, key=KEY))}}
        return {'tool_calls': [action]}, 'tool_calls'


def history(rt, session):
    with sequential_controller(rt, session, agent='qa-child') as controller:
        reply = rt.command(session, 'HISTORY_GET', {'limit': 32, 'include_rewound': False},
                           controller.client)
    return next(frame['payload']['items'] for frame in reply['events']
                if frame['type'] == 'HISTORY_PAGE')


def wait_history(rt, child, text):
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        snapshot = json.dumps(history(rt, child))
        if text in snapshot:
            return snapshot
        time.sleep(0.1)
    raise RuntimeError('child did not durably settle the expected input')


def wait_initial_settlement(rt, parent, child):
    # The child's public reply precedes the parent's committed work receipt.
    # Use the fixture's own read-only SQLite connection as the synchronization barrier.
    db = rt.root / 'store' / 'norte-code' / 'sessions.db'
    deadline = time.monotonic() + 12
    with closing(sqlite3.connect(f'{db.as_uri()}?mode=ro', uri=True)) as conn:
        while time.monotonic() < deadline:
            raw, = conn.execute('SELECT stats FROM logical_sessions WHERE key=?', (parent,)).fetchone()
            stats = json.loads(raw) or {}
            record = stats.get('supervised_work', {}).get(OWNER, {}).get(KEY, {})
            terminal = record.get('terminal')
            if terminal is not None:
                assert [terminal[0].upper(), terminal[1]] == ['COMPLETED', child], terminal
                return
            time.sleep(0.05)
    raise RuntimeError('initial supervised work did not settle')


def run(binary, granted):
    with TemporaryDirectory(prefix='norte-child-message-') as folder, ExitStack() as cleanup:
        replay = MessageReplay()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), Path(folder), 'sqlite', replay, 'unused.txt', 'fixture')
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        service = rt.config / 'service.json'
        cfg = json.loads(service.read_text())
        cfg['plugin_composition'] = {'bundled': [OWNER]}
        grants = ['run_session_tool', 'supervise_jobs']
        if granted:
            grants.append('message_child_work')
        cfg['agents'][0].update(max_iterations=8, delegates=['qa-child'],
                                approvals={'allow': ['child_work']},
                                plugins={OWNER: {'capabilities': grants}})
        cfg['agents'].append(dict(id='qa-child', name='Child', default_provider='fixture',
                                  default_model='child-model', max_iterations=2))
        save(service, cfg)
        models = rt.config / 'models.json'
        available = json.loads(models.read_text())
        available['models'].append(dict(available['models'][0], id='child-model'))
        save(models, available)
        cleanup.callback(rt.stop)
        rt.start()
        parent = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'child messaging'})['session_id']
        def turn(text):
            return rt.cli('--session-id', parent, '--timeout', '15', '-p', text)

        assert turn('BENCH_CHILD_PARENT_SETUP') == READY
        children = rt.api(f'sessions/{parent}/children')['children']
        assert len(children) == 1
        child = children[0]['session_id']
        wait_initial_settlement(rt, parent, child)
        wait_history(rt, child, FIRST_REPLY)
        assert turn('BENCH_CHILD_PARENT_MESSAGE') == DONE
        wait_history(rt, child, NEXT_REPLY if granted else FIRST_REPLY)
        rt.stop()
        rt.start()
        assert turn('BENCH_CHILD_PARENT_RETRY') == DONE
        assert len(replay.results) == 4 and replay.steps == 8, replay.results
        expected = [ACCEPTED, ACCEPTED, INVALID, ACCEPTED] if granted else [DENIED] * 4
        assert all(witness in result for witness, result in zip(expected, replay.results)), replay.results
        durable = json.dumps(history(rt, child))
        assert durable.count(MESSAGE) == int(granted) and CONFLICT not in durable
        assert durable.count(FIRST_REPLY) == 1
        calls = replay.child_received
        assert len(calls) == (2 if granted else 1), calls
        assert sum(MESSAGE in text for text in calls) == int(granted), calls
        assert not any(CONFLICT in text for text in calls), calls
        return {'grant': granted, 'parent_requests': replay.steps, 'child_requests': len(calls),
                'repeated_receipt': granted, 'conflict_rejected': True, 'restart_history': True,
                'sha256': digest(binary)}


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, required=True)
    binary = parser.parse_args().binary.resolve(strict=True)
    for granted in (False, True):
        print(json.dumps(run(binary, granted)))
