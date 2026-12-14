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
QUEUED = 'BENCH_LATER_QUEUED_MESSAGE'
SECOND_ID = 'fixture-message-2'
ACCEPTED = 'Follow-up accepted.'
DENIED = 'operation not granted'
INVALID = 'invalid extension input'
READY = 'child-messages-parent-ready'
DONE = 'child-messages-parent-complete'
FIRST_REPLY = 'child-initial-complete'
NEXT_REPLY = 'child-followup-complete'


class MessageReplay(Replay):
    def __init__(self, crash=False):
        self.crash = crash
        self.child_started = threading.Event()
        self.child_received = []
        self.results = []
        self.steps = 0
        super().__init__()

    def select_reply(self, payload, user, last):
        if payload['model'] == 'child-model':
            with self.lock:
                self.child_received.append(user)
            if QUEUED in user:
                assert self.release.is_set(), 'queued work ran before restart'
                return {'content': 'queued-child-complete'}, 'stop'
            if MESSAGE in user:
                if self.crash in ('dispatch', 'queued', 'legacy'):
                    self.waiting.set()
                    assert self.release.wait(24), "fault test did not release provider"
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
        if self.crash == 'legacy' and self.steps == 9:
            assert 'message_agent' in {t['function']['name'] for t in payload['tools']}
            cmd = {'child_session_id': self.child, 'content': 'BENCH_LEGACY_WAKE_CONTROL',
                   'delivery': 'queue'}
            return {'tool_calls': [{'index': 0, 'id': 'explicit-independent-wake', 'type': 'function',
                    'function': {'name': 'message_agent', 'arguments': json.dumps(cmd)}}]}, 'tool_calls'
        if self.crash == 'legacy' and self.steps == 10:
            assert last['role'] == 'tool'
            self.wake_result = str(last['content'])
            return {'content': DONE}, 'stop'
        if self.steps in (4, 5, 6, 8):
            assert last['role'] == 'tool'
            self.results.append(str(last['content']))
        if self.steps in (3, 4, 5, 7):
            assert self.child_started.is_set(), 'child initial inference never began'
            if self.crash in ('queued','legacy') and self.steps in (5, 7):
                assert self.waiting.wait(10), 'first operation must own the worker'
                return self.call({'operation': 'message', 'message_id': SECOND_ID, 'text': QUEUED})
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


def wait_receipt(rt, child, identity, phase):
    db = rt.root / 'store' / 'norte-code' / 'sessions.db'
    deadline = time.monotonic() + 10
    with closing(sqlite3.connect(f'{db.as_uri()}?mode=ro', uri=True)) as conn:
        while time.monotonic() < deadline:
            raw, = conn.execute('SELECT stats FROM logical_sessions WHERE key=?', (child,)).fetchone()
            stats = json.loads(raw)
            receipt = stats['child_messages'].get(identity)
            assert not isinstance(receipt, str), 'outbound request lacks a durable dispatch claim'
            if receipt and receipt.get('phase') == phase:
                return stats
            time.sleep(0.04)
    raise RuntimeError(f'operation never reached {phase}')


def run(binary, granted, crash=False, legacy_binary=None):
    with TemporaryDirectory(prefix='norte-child-message-') as folder, ExitStack() as cleanup:
        replay = MessageReplay(crash)
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(legacy_binary or binary), Path(folder), 'sqlite', replay, 'unused.txt', 'fixture')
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
        if legacy_binary:
            cfg['agents'][0]['approvals']['allow'].append('message_agent')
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
        parent = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'child messaging'})['session_id']
        def turn(text):
            return rt.cli('--session-id', parent, '--timeout', '15', '-p', text)

        assert turn('BENCH_CHILD_PARENT_SETUP') == READY
        assert replay.child_started.wait(10), 'initial work did not reach the child provider'
        children = rt.api(f'sessions/{parent}/children')['children']
        assert len(children) == 1, children
        child = children[0]['session_id']
        replay.child = child
        wait_initial_settlement(rt, parent, child)
        wait_history(rt, child, FIRST_REPLY)
        assert turn('BENCH_CHILD_PARENT_MESSAGE') == DONE
        if crash:
            if legacy_binary:
                assert replay.waiting.wait(10)
                db = rt.root / 'store' / 'norte-code' / 'sessions.db'
                with closing(sqlite3.connect(f'{db.as_uri()}?mode=ro', uri=True)) as conn:
                    raw, = conn.execute('SELECT stats FROM logical_sessions WHERE key=?',(child,)).fetchone()
                    stats=json.loads(raw)
                    assert isinstance(stats['child_messages'][SECOND_ID], str), 'not a v9 receipt'
                    assert stats['pending_delegator_messages'] == ['Message from delegator:\n' + QUEUED]
            elif crash in ('dispatch', 'queued'):
                assert replay.waiting.wait(10), 'provider did not receive first operation'
                stats = wait_receipt(rt, child, IDENTITY, 'dispatching')
                queue = stats.get('pending_delegator_messages', [])
                assert all(item['id'] != IDENTITY for item in queue), 'started item still replayable'
                if crash == 'queued':
                    assert len(queue) == 1 and queue[0]['id'] == SECOND_ID and QUEUED in queue[0]['text']
                    assert stats['child_messages'][SECOND_ID]['phase'] == 'queued'
                    assert not any(QUEUED in text for text in replay.child_received)
            else:
                wait_receipt(rt, child, IDENTITY, 'settled')
                wait_history(rt, child, NEXT_REPLY)
            # The only process targeted is this fixture's private foreground daemon.
            rt.proc.kill()
            assert rt.proc.wait(timeout=4) == -9
            replay.release.set()
        else:
            wait_history(rt, child, NEXT_REPLY if granted else FIRST_REPLY)
            if granted:
                # The child reply is visible before the supervisor commits its receipt.
                # This clean-restart control is intentionally not the dispatch-crash case.
                wait_receipt(rt, child, IDENTITY, 'settled')
        rt.stop()
        rt.binary = str(binary)
        rt.start()
        assert turn('BENCH_CHILD_PARENT_RETRY') == DONE
        assert len(replay.results) == 4 and replay.steps == 8, replay.results
        expected = [ACCEPTED, ACCEPTED, INVALID, ACCEPTED] if granted else [DENIED] * 4
        if crash == 'queued':
            expected = [ACCEPTED] * 4
            wait_history(rt, child, 'queued-child-complete')
        if legacy_binary:
            expected = [ACCEPTED, ACCEPTED, ACCEPTED, 'delivery outcome indeterminate']
            assert turn('BENCH_LEGACY_WAKE_CHECK') == DONE
            assert 'CHILD_MESSAGE_REVIEW_REQUIRED' in replay.wake_result, replay.wake_result
            with closing(sqlite3.connect(f'{db.as_uri()}?mode=ro', uri=True)) as conn:
                raw, = conn.execute('SELECT stats FROM logical_sessions WHERE key=?',(child,)).fetchone()
                kept = json.loads(raw)['pending_delegator_messages']
                assert len(kept)==1 and QUEUED in json.dumps(kept)
        if crash == 'dispatch':
            expected[-1] = "delivery outcome indeterminate"
        assert all(witness in result for witness, result in zip(expected, replay.results)), replay.results
        durable = json.dumps(history(rt, child))
        assert CONFLICT not in durable
        if crash not in ('dispatch', 'queued', 'legacy'):
            assert durable.count(MESSAGE) == int(granted)
        else:
            assert NEXT_REPLY not in durable
        if crash == 'queued':
            assert durable.count(QUEUED) == 1 and durable.count('queued-child-complete') == 1
        assert durable.count(FIRST_REPLY) == 1
        calls = replay.child_received
        assert len(calls) == ((3 if crash == 'queued' else 2) if granted else 1), calls
        assert sum(MESSAGE in text for text in calls) == int(granted), calls
        assert sum(QUEUED in text for text in calls) == int(crash == 'queued'), calls
        assert not any(CONFLICT in text for text in calls), calls
        return {'grant': granted, 'parent_requests': replay.steps, 'child_requests': len(calls),
                'fault_boundary': crash or None, 'repeated_receipt': granted and crash not in ('dispatch', 'legacy'),
                'indeterminate_after_kill': crash == 'dispatch', 'conflict_rejected': crash not in ('queued','legacy'),
                'legacy_independent_wake_quarantined': bool(legacy_binary),
                'source_sha256': digest(legacy_binary) if legacy_binary else None,
                'restart_history': True,
                'sha256': digest(binary)}


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--crash', nargs='?', const='dispatch', choices=['queued','dispatch','settled'],
                        help='SIGKILL isolated service at one witnessed durable boundary')
    parser.add_argument('--migrate-from', type=Path, help='v9 stock binary used to create a genuinely ambiguous legacy FIFO')
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    if args.migrate_from:
        print(json.dumps(run(binary, True, 'legacy', args.migrate_from.resolve(strict=True))))
    else:
        for granted in ([True] if args.crash else [False, True]):
            print(json.dumps(run(binary, granted, args.crash)))
