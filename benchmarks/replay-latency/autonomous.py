#!/usr/bin/env python3
"""Exercise a real child completion and parent continuation in a private terminal."""
import argparse
import difflib
from contextlib import closing, ExitStack
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import threading
import time
import urllib.request
import uuid

from terminal import Terminal, Runtime, Replay, digest
from runtime import save

FIRST = 'qa-amber-first'
FOLLOW = 'qa-river-back'
CHILD = 'qa-child-fern'
CONTROL = 'qa-control-confirmed'
REQUEST = 'Run the single synthetic delegation.'
VERIFY = 'Reply to the controller check.'
TASK = 'Return the isolated child result for this fixture.'


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


class CheckedScreen(Terminal):
    def expect(self, marker):
        try:
            return super().expect(marker)
        except RuntimeError as error:
            raise RuntimeError(f'missing screen witness: {marker}') from error

    def draft(self):
        self.expect('ready')
        # Header "ready" is also painted before the draft connection finishes.
        def connected():
            lines = self.run('capture-pane', '-p', '-t', 'probe').decode().splitlines()
            return (any('fixture' in line for line in lines) and lines
                    and lines[-1].lstrip().startswith('● ready'))
        wait_for(connected, 'configured provider and ready connection footer')

    def composed(self, text):
        self.run('send-keys', '-t', 'probe', '-l', text)
        self.expect(text)


class DelegationReplay(Replay):
    """Only inference is scripted. The real tool, session and work scheduler run."""
    def __init__(self, extension=False):
        self.extension = extension
        self.child_started = threading.Event()
        self.child_reply = threading.Event()
        self.steps = 0
        self.child_calls = 0
        self.verify_input = None
        super().__init__()

    def select_reply(self, payload, user, last):
        if payload['model'] == 'child-model':
            with self.lock:
                self.child_calls += 1
            self.child_started.set()
            if not self.release.wait(45):
                return {'content': 'unexpected-child-or-barrier-timeout'}, 'stop'
            self.child_reply.set()
            return {'content': CHILD}, 'stop'
        with self.lock:
            self.steps += 1
            step = self.steps
        if step == 1 and 'BENCH_PLAIN' in user:
            return super().select_reply(payload, user, last)
        if step == 2 and REQUEST in user:
            exposed = {t.get('function', {}).get('name') for t in payload.get('tools', [])}
            name = 'child_work' if self.extension else 'spawn_agent'
            require(name in exposed, f'host did not expose {name}')
            args = ({'operation': 'submit', 'key': 'qa-first', 'profile': 'qa-child', 'task': TASK,
                     'notify_parent': True} if self.extension else
                    {'agent_id': 'qa-child', 'task': TASK, 'lifetime': 'session', 'title': 'qa-child'})
            call = {'id': 'qa-spawn', 'index': 0, 'type': 'function',
                    'function': {'name': name, 'arguments': json.dumps(args)}}
            return {'tool_calls': [call]}, 'tool_calls'
        if step == 3 and self.child_started.wait(12):
            return {'content': FIRST}, 'stop'
        if step == 4 and self.child_reply.is_set():
            return {'content': FOLLOW}, 'stop'
        if step == 5:
            match = difflib.SequenceMatcher(None, VERIFY, user).find_longest_match()
            self.verify_input = dict(exact=VERIFY in user, characters=len(user),
                                     intended_fragment=VERIFY[match.a:match.a + match.size],
                                     intended_start=match.a, observed_start=match.b)
            if VERIFY in user:
                return {'content': CONTROL}, 'stop'
        return {'content': 'unexpected-parent-request'}, 'stop'


def event_stream(rt, session, cursor, client=None, *, hold_control=False):
    client = client or str(uuid.uuid4())
    mode = 'mode=controller&takeover=true' if hold_control else 'mode=observer&takeover=false'
    path = f'/raep/v1/sessions/{session}/events?agent_id=norte-code&{mode}'
    url = f'{rt.base}{path}&resume_from_seq={cursor}&client_id={client}'
    request = urllib.request.Request(url, headers={'accept': 'text/event-stream', 'x-norte-client-id': client})
    return urllib.request.build_opener(urllib.request.ProxyHandler({})).open(request, timeout=12)


def journal(db, session, cursor):
    with closing(sqlite3.connect(f'{db.as_uri()}?mode=ro', uri=True)) as conn:
        rows = conn.execute('SELECT frame FROM replay_frames WHERE session_id=? AND seq>? ORDER BY seq',
                            (session, cursor))
        return [json.loads(raw) for raw, in rows]


def lifecycle(frames, session):
    for frame in frames:
        if frame.get('session_id') != session:
            continue
        payload = frame['payload']
        if frame['type'] == 'TURN_STATE_CHANGED' and payload['state'] in (
                'STARTED', 'COMPLETED', 'FAILED', 'CANCELLED', 'STOPPED'):
            mark = payload['state']
        elif frame['type'] == 'TOKEN_DELTA' and payload['channel'].lower() == 'text':
            mark = payload['delta']
        else:
            continue
        yield frame['seq'], frame['turn_id'], mark


def checked(rows, marker):
    require([row[2] for row in rows] == ['STARTED', marker, 'COMPLETED'], 'unexpected turn lifecycle')
    require(rows[0][1] and len({row[1] for row in rows}) == 1, 'missing or divergent turn identity')
    require(rows[0][0] < rows[1][0] < rows[2][0], 'non-monotonic event sequence')
    return rows


def from_sse(stream, session, cursor, marker):
    deadline = time.monotonic() + 15

    def frames():
        for line in stream:
            require(time.monotonic() < deadline, 'SSE terminal timeout')
            if line.startswith(b'data:'):
                yield json.loads(line[5:])

    rows = []
    for point in lifecycle(frames(), session):
        if point[0] <= cursor:
            continue
        rows.append(point)
        if point[2] in ('COMPLETED', 'FAILED', 'CANCELLED', 'STOPPED'):
            return checked(rows, marker)
    raise RuntimeError('stream ended without terminal')


def wait_for(read, description, seconds=12):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        result = read()
        if result:
            return result
        time.sleep(.05)
    raise RuntimeError(f'timed out: {description}')


def from_store(db, session, cursor, marker):
    def read():
        rows = list(lifecycle(journal(db, session, cursor), session))
        if rows and rows[-1][2] in ('COMPLETED', 'FAILED', 'CANCELLED', 'STOPPED'):
            return checked(rows, marker)
    return wait_for(read, 'SQLite terminal ' + marker)


def reopen(binary, rt, root, db, session, cursor, stack, emit, takeover, replay, readiness):
    title = next(s.get('title') or 'Untitled session' for s in rt.api('sessions')['sessions']
                 if s['session_id'] == session)
    screen = CheckedScreen(binary, rt, root)
    stack.callback(screen.stop)
    screen.draft()

    def cells():
        return screen.run('capture-pane', '-p', '-t', 'probe').decode()

    def attachment(after, role=None, client=None):
        for f in journal(db, session, after):
            p = f['payload']
            if (f['type'] == 'SESSION_ATTACHED' and p.get('client_id')
                    and p.get('mode') in ('observer', 'controller')
                    and (not role or p['mode'] == role)
                    and (not client or p['client_id'] == client)):
                return f

    if takeover:
        # Only after the detached continuation is durable. Keep a distinct real
        # controller connected so opening the TUI cannot regain control by default.
        peer = str(uuid.uuid4())
        stack.enter_context(event_stream(rt, session, cursor, peer, hold_control=True))
        held = wait_for(lambda: attachment(cursor, 'controller', peer), 'peer controller lease')
        emit('peer_holds_control', client=peer, seq=held['seq'])
    screen.run('send-keys', '-t', 'probe', '-l', '/open ' + session)
    wait_for(lambda: any(title[:8] in line and ' · ' + session[:8] in line
                         for line in cells().splitlines()), 'session suggestion')
    # No other client attaches between this watermark and the navigation.
    before = max((f['seq'] for f in journal(db, session, cursor)), default=cursor)
    screen.run('send-keys', '-t', 'probe', 'Enter')
    opened = wait_for(lambda: attachment(before), 'target session attachment')
    mode = opened['payload']['mode']
    emit('selected', session=session, role=mode, seq=opened['seq'])
    screen.expect('attached to ')
    seen = set()
    for key in (None, 'PageUp', 'PageUp', 'PageUp', 'C-End'):
        if key:
            screen.run('send-keys', '-t', 'probe', key)
            time.sleep(.35)
        text = cells()
        seen.update(marker for marker in (FIRST, FOLLOW) if marker in text)
    require(seen == {FIRST, FOLLOW}, 'reopened transcript lacks one or both parent responses')
    emit('reopened_transcript', first=True, continuation=True)
    if not takeover:
        return
    viewer = opened['payload']['client_id']
    require(mode == 'observer' and viewer != peer, 'new TUI did not attach as a distinct observer')
    screen.expect('Alt+C')
    screen.run('send-keys', '-t', 'probe', 'M-c')
    grant = wait_for(lambda: attachment(opened['seq'], 'controller', viewer), 'explicit TUI takeover grant')
    emit('explicit_takeover', client=viewer, seq=grant['seq'])
    # An actual write/read response proves authority; a toast alone does not.
    before_text = cells()
    if readiness in ('client', 'draft'):
        if readiness == 'draft':
            # Probe early local text without asking the server to write before UI readiness.
            screen.run('send-keys', '-t', 'probe', '-l', VERIFY)
            screen.expect('● controller')
            screen.expect(VERIFY)
        else:
            screen.expect('● controller')
            screen.composed(VERIFY)
        emit('client_control_and_composer_verified', early_text=readiness == 'draft')
        screen.run('send-keys', '-t', 'probe', 'Enter')
    else:
        screen.submit(VERIFY)
    try:
        screen.expect(CONTROL)
    except RuntimeError:
        final_text = cells()
        frames = journal(db, session, grant['seq'])
        emit('control_failure', readiness=readiness, provider_parent_steps=replay.steps, provider_child_calls=replay.child_calls,
             provider_input=replay.verify_input,
             post_grant_types=[f['type'] for f in frames],
             post_grant_states=[f['payload'].get('state') for f in frames if f['type'] == 'TURN_STATE_CHANGED'],
             durable_marker=any(f['payload'].get('delta') == CONTROL for f in frames),
             still_observer_at_send='Alt+C' in before_text, still_observer_now='Alt+C' in final_text,
             rendered_prompt=VERIFY in final_text, rendered_control=CONTROL in final_text)
        raise
    turn = from_store(db, session, cursor, CONTROL)
    emit('control_verified', turn=turn, readiness=readiness, provider_input=replay.verify_input)


def run(binary, mode, takeover, emit, extension=False, readiness='host'):
    with TemporaryDirectory(prefix='norte-child-pty-') as tmp, ExitStack() as stack:
        root = Path(tmp)
        replay = DelegationReplay(extension)
        stack.callback(replay.server_close)
        stack.callback(replay.shutdown)
        rt = Runtime(str(binary), root, 'sqlite', replay, 'fixture.txt', 'unused')
        cfg = json.loads((rt.config / 'service.json').read_text())
        cfg['agents'][0].update(delegates=['qa-child'], approvals={'allow': ['spawn_agent']},
                                tools={'auto_turn_on_job_end': True})
        if extension:
            cfg['plugin_composition'] = {'bundled': ['session-orchestration']}
            cfg['agents'][0]['approvals'] = {'allow': ['child_work']}
            cfg['agents'][0]['plugins'] = {'session-orchestration': {'capabilities': ['run_session_tool', 'supervise_jobs']}}
            emit('extension', distribution='bundled', tool='child_work')
        cfg['agents'].append(dict(id='qa-child', name='Child', default_provider='fixture',
                                  default_model='child-model', max_iterations=2))
        save(rt.config / 'service.json', cfg)
        models = json.loads((rt.config / 'models.json').read_text())
        models['models'].append(dict(models['models'][0], id='child-model'))
        save(rt.config / 'models.json', models)
        stack.callback(rt.stop)
        stack.callback(replay.release.set)
        rt.start()
        db = root / 'store' / 'norte-code' / 'sessions.db'
        screen = CheckedScreen(binary, rt, root)
        stack.callback(screen.stop)
        screen.expect('ready')
        emit('draft_header_visible')
        screen.draft()
        emit('draft_connection_ready')
        screen.composed('BENCH_PLAIN')
        emit('warm_prompt_in_composer')
        screen.run('send-keys', '-t', 'probe', 'Enter')
        wait_for(lambda: replay.steps >= 1, 'warm request at provider')
        emit('warm_provider_received')
        sessions = rt.api('sessions')['sessions']
        require(len(sessions) == 1, 'ambiguous parent session')
        session = sessions[0]['session_id']
        warm = from_store(db, session, 0, 'bench-ok')
        cursor = warm[-1][0]
        emit('warm_durable_terminal', events=warm)
        screen.expect('bench-ok')
        emit('warm_reply_rendered')
        screen.expect('ready')
        stream = stack.enter_context(event_stream(rt, session, cursor))
        screen.composed(REQUEST)
        screen.run('send-keys', '-t', 'probe', 'Enter')
        emit('delegation_submitted')
        first = from_sse(stream, session, cursor, FIRST)
        emit('delegation_first_sse_terminal', events=first)
        require(first == from_store(db, session, cursor, FIRST), 'first turn differs from journal')
        require(replay.child_started.is_set() and not replay.child_reply.is_set(), 'child not pending')
        children = rt.api(f'sessions/{session}/children')['children']
        require(len(children) == 1 and children[0]['session_id'] != session, 'missing independent child')
        child = children[0]['session_id']
        screen.expect(FIRST)
        emit('parent_finished_child_held', session=session, child=child, first=first)
        if mode == 'detached':
            stream.close()
            screen.stop()
        replay.release.set()
        # In detached mode no TUI/SSE/REST client is open during this wait.
        cursor = first[-1][0]
        durable = from_store(db, session, cursor, FOLLOW)
        child_rows = from_store(db, child, 0, CHILD)
        emit('durable_continuation', mode=mode, parent=durable, child=child_rows)
        if mode == 'detached':
            stream = stack.enter_context(event_stream(rt, session, cursor))
        observed = from_sse(stream, session, cursor, FOLLOW)
        require(observed == durable and first[0][1] != observed[0][1], 'replay or turn identity mismatch')
        if mode == 'detached':
            reopen(binary, rt, root, db, session, observed[-1][0], stack, emit, takeover, replay, readiness)
        else:
            screen.expect(FIRST)
            screen.expect(FOLLOW)
        require(replay.steps == 4 + int(takeover) and replay.child_calls == 1, 'unexpected provider calls')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--mode', choices=['live', 'detached'], required=True)
    parser.add_argument('--takeover', action='store_true', help='verify write authority after reopening')
    parser.add_argument('--orchestration', action='store_true', help='select the bundled session-orchestration plugin and use its real child_work tool')
    parser.add_argument('--takeover-readiness', choices=['host', 'client', 'draft'], default='host',
                        help='send on the host grant, after client readiness, or buffer early text and send on client readiness')
    args = parser.parse_args()
    if args.takeover and args.mode != 'detached':
        parser.error('--takeover requires --mode detached')
    binary = args.binary.resolve(strict=True)
    signature = digest(binary)

    def emit(stage, **fields):
        print(json.dumps(dict(stage=stage, **fields)), flush=True)

    emit('inputs', binary_sha256=signature, runner_sha256=digest(Path(__file__)))
    run(binary, args.mode, args.takeover, emit, args.orchestration, args.takeover_readiness)
    require(digest(binary) == signature, 'binary changed during probe')
    emit('complete', mode=args.mode, binary_sha256=signature)


if __name__ == '__main__':
    main()
