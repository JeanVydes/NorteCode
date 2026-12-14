"""Assertions operate on real process output, RAEP acknowledgments or durable state."""
import concurrent.futures as cf
import sys
import fcntl, hashlib, json, os, pty, select, signal, struct, subprocess, termios, threading, time, uuid

def check(ok, reason):
    if not ok:
        raise ValueError(reason)

def run_case(name, ctx):
    rt, replay, plan, token = ctx
    if name == 'session_fanout':
        count = plan['concurrency']
        with cf.ThreadPoolExecutor(count) as pool:
            futures = [pool.submit(rt.api, 'sessions', {'agent_id': 'norte-code', 'title': 'fanout'}) for _ in range(count)]
            ids = {f.result()['session_id'] for f in futures}
        listing = json.dumps(rt.api('sessions'))
        check(len(ids) == count and all((key in listing for key in ids)), 'concurrent sessions lost')
        return {'sessions_created': count, 'concurrency': count}
    if name == 'store_restart':
        session = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'durable-marker'})['session_id']
        rt.stop()
        rt.start()
        check(session in json.dumps(rt.api('sessions')), 'persisted session missing after restart')
        return {'restored_sessions': 1}
    if name == 'history_pages':
        session = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'history-pages'})['session_id']
        for i in range(3):
            check(rt.cli('-p', f'BENCH_HISTORY_{i}', '--session-id', session) == 'bench-ok', 'build history')
        cursor = None
        ids = set()
        pages = 0
        markers = set()
        with rt.controller(session) as (identity, _stream):
            while pages < 9:
                payload = {'limit': 2, 'include_rewound': False}
                if cursor:
                    payload['before_turn_id'] = cursor
                reply = rt.command(session, 'HISTORY_GET',payload,identity)
                result = next((e['payload'] for e in reply['events'] if e['type'] == 'HISTORY_PAGE'))
                items = result['items']
                pages += 1
                check(len(items) <= 2, 'history exceeded requested page size')
                for item in items:
                    item_id = item.get('id')
                    if item_id:
                        check(item_id not in ids, 'duplicate history item')
                        ids.add(item_id)
                    for i in range(3):
                        if f'BENCH_HISTORY_{i}' in json.dumps(item):
                            markers.add(i)
                if not result['has_more']:
                    break
                following = result.get('next')
                check(following and following != cursor, 'missing or stuck history cursor')
                cursor = following
        check(pages >= 2 and len(markers) == 3 and (not result['has_more']), 'history incomplete')
        return {'turns': 3, 'history_pages': pages, 'distinct_prompts': len(markers)}
    if name == 'raep_turn':
        session = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'direct'})['session_id']
        with rt.controller(session) as (identity, stream):
            reply = rt.command(session, 'USER_INPUT', {'prompt': 'BENCH_DIRECT', 'queue_policy': 'reject'}, identity, str(uuid.uuid4()))
            check(reply.get('accepted') is True, 'direct input not accepted')
            deltas = []
            start = time.monotonic_ns()
            first = None
            for _ in range(1000):
                line = stream.readline()
                if not line:
                    break
                if not line.startswith(b'data:'):
                    continue
                event = json.loads(line[5:])
                payload = event.get('payload', {})
                if event['type'] == 'TOKEN_DELTA':
                    if first is None:
                        first = (time.monotonic_ns() - start) / 1000000.0
                    deltas.append(json.dumps(payload))
                if event['type'] == 'TURN_STATE_CHANGED' and payload.get('state') in ('COMPLETED', 'FAILED', 'STOPPED', 'CANCELLED'):
                    check(payload['state'] == 'COMPLETED' and 'bench-ok' in ''.join(deltas), 'direct stream did not return expected answer')
                    return {'turns': 1, 'first_delta_after_accept_ms': first, 'deltas': len(deltas)}
            raise ValueError('no terminal RAEP outcome')
    if name == 'repo_repair':
        target = rt.workspace / 'calc.py'
        target.write_text('def triangular(n):\n    return n\n')
        oracle = rt.workspace / 'verify.py'
        oracle.write_text('from calc import triangular\nassert all(triangular(n)==sum(range(n+1)) for n in (0,1,2,7,19))\n')
        cmd = [sys.executable, '-B', str(oracle)]

        def execute():
            return subprocess.run(cmd, cwd=rt.workspace, env=rt.env, capture_output=True, timeout=4).returncode
        check(execute() != 0, 'bad starter fixture unexpectedly passed')
        check(rt.cli('-p', 'BENCH_REPAIR: repair triangular in calc.py', '--timeout', '8') == 'patch-applied', 'turn did not finish')
        check(target.read_text() == 'def triangular(n):\n    return n * (n + 1) // 2\n', 'expected workspace patch missing')
        check(execute() == 0, 'fixture tests still failing')
        return {'turns': 1, 'fixture_tests': 5, 'oracle_transition': 'red_to_green'}
    if name == 'plain_turn':
        check(rt.cli('-p', 'BENCH_PLAIN', '--timeout', '8') == 'bench-ok', 'wrong final response')
        return {'turns': 1}
    if name == 'tool_read':
        check(rt.cli('-p', 'BENCH_READ', '--timeout', '8') == token, 'real file content not returned')
        return {'turns': 1, 'verified_fixture_digest': hashlib.sha256(token.encode()).hexdigest()}
    if name == 'parallel_turns':
        count = plan['concurrency']
        with cf.ThreadPoolExecutor(count) as pool:
            futures = [pool.submit(rt.cli, '-p', f'BENCH_PARALLEL_{i}', '--timeout', '8') for i in range(count)]
            check(all((f.result() == 'bench-ok' for f in futures)), 'incomplete concurrent turns')
        return {'turns': count, 'concurrency': count}
    if name == 'recovery':
        session = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'durability'})['session_id']
        check(rt.cli('-p', 'BENCH_PERSIST', '--session-id', session) == 'bench-ok', 'pre-restart turn failed')
        rt.stop()
        rt.start()
        result = rt.api('sessions')
        check(session in json.dumps(result), 'session missing after restart')
        check(rt.cli('-p', 'BENCH_RESUME', '--session-id', session) == 'bench-ok', 'session cannot resume')
        with replay.lock:
            seen = replay.calls[-1]['messages']
        check(seen >= 4, 'persisted history not passed to provider')
        return {'turns': 2, 'post_restart_provider_messages': seen}
    if name in ('cancel_turn', 'cancel_before_headers'):
        session = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'cancel'})['session_id']
        replay.waiting.clear()
        replay.release.clear()
        try:
            with rt.controller(session) as (identity, stream):
                turn_id = str(uuid.uuid4())
                reply = rt.command(session, 'USER_INPUT', {'prompt': 'BENCH_WAIT_HEADERS' if name=='cancel_before_headers' else 'BENCH_WAIT_STREAM', 'queue_policy': 'reject'}, identity, turn_id)
                check(reply.get('accepted') is True, 'input was not accepted')
                check(replay.waiting.wait(7), 'provider request never arrived')
                start = time.monotonic_ns()
                reply = rt.command(session, 'CANCEL_TURN', {}, identity, turn_id)
                check(reply.get('accepted') is True, 'cancel not accepted')
                events = 0
                states=[]
                while events < 250 and time.monotonic_ns() - start < 7000000000:
                    try:line = stream.readline()
                    except TimeoutError as e: raise ValueError(f"cancel accepted, terminal not observed; states={states}") from e
                    if not line:
                        break
                    if not line.startswith(b'data:'):
                        continue
                    event = json.loads(line[5:])
                    events += 1
                    if event.get('type')=='TURN_STATE_CHANGED':states.append((event.get('payload',{}).get('state'),event.get('payload',{}).get('stop_reason')))
                    if event.get('type') != 'TURN_STATE_CHANGED' or event.get('turn_id') != turn_id:
                        continue
                    state = event.get('payload', {}).get('state')
                    if state in ('COMPLETED', 'FAILED'):
                        reason = event.get('payload', {}).get('stop_reason')
                        raise ValueError(f'accepted cancellation reported {state}/{reason} for same turn')
                    if state in ('CANCELLED', 'STOPPED'):
                        return {'cancel_observed_ms': (time.monotonic_ns() - start) / 1000000.0, 'events_seen': events}
                raise ValueError('no terminal cancellation on RAEP event stream')
        finally:
            replay.release.set()
    if name == 'tui_first_frame':
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 32, 110, 0, 0))
        proc = subprocess.Popen([rt.binary, 'tui'], stdin=slave, stdout=slave, stderr=slave, cwd=rt.workspace, env=rt.env, start_new_session=True)
        os.close(slave)
        rendered = bytearray()
        limit = time.monotonic() + 6
        try:
            while time.monotonic() < limit and len(rendered) < 1000000:
                if not select.select([master], [], [], 0.1)[0]:
                    continue
                try:
                    data = os.read(master, 65536)
                except OSError:
                    break
                rendered.extend(data)
                if b'\x1b[' in rendered and any((w in rendered.lower() for w in [b'norte', b'session', b'model'])):
                    return {'bytes_to_frame': len(rendered), 'terminal_cells': [110, 32]}
            raise ValueError('no identifiable TUI frame')
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()
            os.close(master)
    raise ValueError('unknown workload: ' + name)
