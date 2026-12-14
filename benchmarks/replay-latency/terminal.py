#!/usr/bin/env python3
"""Trace one synthetic response through the real host, observer and terminal output."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import queue
import re
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
import uuid

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tools/benchmark-harness'))
sys.path.insert(0, str(ROOT / 'benchmarks/concurrent-turns'))
from replay import Replay
from run import digest, git, tree_digest
from runtime import Runtime
from waves import measure

CLOCK = time.monotonic_ns
TOKEN = re.compile(r'NC-LATENCY-[0-9]+')
def marker(prompt):
    return 'render-' + hashlib.sha256(prompt.encode()).hexdigest()[:12]


class MeasuredReplay(Replay):
    def __init__(self):
        self.writes = {}
        super().__init__()

    def plain_reply(self, user):
        found = TOKEN.search(user)
        return marker(found.group()) if found else super().plain_reply(user)

    def before_text_write(self, text):
        if text.startswith('render-'):
            with self.lock:
                self.writes[text] = CLOCK()


class Terminal:
    """A private tmux server decodes incremental ANSI writes into terminal cells."""
    def __init__(self, binary, rt, root):
        self.command = ['tmux','-S',str(root/'terminal.sock'),'-f','/dev/null']
        self.env = rt.env
        self.run('new-session','-d','-x','110','-y','35','-c',str(rt.workspace),'-s','probe',str(binary),'tui')

    def run(self,*args):
        return subprocess.run([*self.command,*args],env=self.env,capture_output=True,
                              timeout=3,check=True).stdout

    def submit(self, prompt):
        self.run('send-keys','-t','probe','-l',prompt,';','send-keys','-t','probe','Enter')

    def expect(self, pattern):
        end = time.monotonic()+10
        while time.monotonic()<end:
            pane = self.run('capture-pane','-p','-t','probe')
            stamp=CLOCK()
            if pattern.encode() in pane:
                return stamp
            time.sleep(.015)
        raise RuntimeError('expected terminal fixture marker not observed')

    def stop(self):
        subprocess.run([*self.command,'kill-server'],env=self.env,capture_output=True,timeout=3)


def observer(rt, session, stack):
    client = str(uuid.uuid4())
    url = f'{rt.base}/raep/v1/sessions/{session}/events?agent_id=norte-code&mode=observer&takeover=false&client_id={client}'
    response = urllib.request.build_opener(urllib.request.ProxyHandler({})).open(
        urllib.request.Request(url, headers={'accept':'text/event-stream','x-norte-client-id':client}), timeout=12)
    box = queue.Queue()
    def read():
        try:
            for line in response:
                if line.startswith(b'data:'):
                    stamp = CLOCK()
                    frame = json.loads(line[5:])
                    payload = frame.get('payload', {})
                    if frame.get('type') == 'TOKEN_DELTA' and payload.get('channel','').lower() == 'text':
                        box.put(('delta', stamp, frame.get('turn_id'), payload.get('delta')))
                    if frame.get('type') == 'TURN_STATE_CHANGED' and payload.get('state') in ('COMPLETED','FAILED','STOPPED','CANCELLED'):
                        box.put(('terminal', stamp, frame.get('turn_id'), payload['state']))
        except (OSError, ValueError):
            pass
    threading.Thread(target=read, daemon=True).start()
    stack.callback(response.close)
    return box


def receive_turn(box, expected):
    deadline = time.monotonic() + 12
    turn = None
    while time.monotonic() < deadline:
        kind, stamp, identity, value = box.get(timeout=max(.01, deadline-time.monotonic()))
        if kind == 'delta' and value == expected:
            assert turn is None and identity, 'duplicate or uncorrelated delta'
            turn, first = identity, stamp
        if turn and kind == 'terminal' and identity == turn:
            assert value == 'COMPLETED', 'incorrect terminal'
            return first, stamp
    raise RuntimeError('missing correlated foreground turn')


def run(binary, backend, rounds, width, peer, warm, receive):
    with tempfile.TemporaryDirectory(prefix='norte-pty-latency-') as tmp, ExitStack() as stack:
        replay = MeasuredReplay()
        stack.callback(replay.server_close)
        stack.callback(replay.shutdown)
        rt = Runtime(str(binary),Path(tmp),backend,replay,'fixture.txt','unused')
        stack.callback(rt.stop)
        rt.start()
        screen = Terminal(binary,rt,Path(tmp))
        stack.callback(screen.stop)
        screen.expect('ready')
        time.sleep(.6)
        screen.submit('BENCH_PLAIN')
        screen.expect('bench-ok')
        if warm == 'ready':
            screen.expect('ready')
        sessions = rt.api('sessions')['sessions']
        assert len(sessions) == 1, 'ambiguous foreground session'
        box = observer(rt,sessions[0]['session_id'],stack) if peer else None
        stack.callback(rt.stop)
        lanes = []
        for _ in range(width-1):
            session = rt.api('sessions',{'agent_id':'norte-code','title':'fixture-background'})['session_id']
            lanes.append((session,*stack.enter_context(rt.controller(session))))
        pool = stack.enter_context(ThreadPoolExecutor(max_workers=max(1,width-1)))
        for number in range(1, rounds+1):
            prompt = f'NC-LATENCY-{number}'
            expected = marker(prompt)
            neighbors = [pool.submit(measure,rt,replay,s,i,stream,'plain') for s,i,stream in lanes]
            start = CLOCK()
            screen.submit(prompt)
            try:
                rendered = screen.expect(expected)
            except RuntimeError as exc:
                watch_end=CLOCK()
                decoded,terminal=receive_turn(box,expected) if peer else (None,None)
                with replay.lock:
                    written, calls = expected in replay.writes, len(replay.calls)
                    sent = replay.writes.get(expected)
                receive(dict(backend=backend,width=width,iteration=number,status='terminal_marker_not_seen',
                             input_to_fixture_write_ns=sent-start if sent else None,
                             fixture_write_to_observer_ns=decoded-sent if sent and peer else None,
                             fixture_write_to_terminal_ns=terminal-sent if sent and peer else None,
                             observed_through_ns_after_input=watch_end-start))
                raise RuntimeError(f'round {number}: marker written={written}, fixture calls={calls}, observer attached={peer}') from exc
            decoded,terminal = receive_turn(box,expected) if peer else (None,None)
            with replay.lock:
                sent = replay.writes.pop(expected)
            assert start <= sent <= rendered
            if peer:
                assert sent <= decoded <= terminal
            others = [future.result(timeout=12) for future in neighbors]
            assert all(row['passed'] for row in others), 'background turn failed'
            overlaps = sum(row['start_ns'] < (terminal or rendered) and row['end_ns'] > start for row in others)
            receive(dict(backend=backend,width=width,iteration=number,status='rendered',observed_background_overlap=overlaps,
                         input_to_fixture_write_ns=sent-start,fixture_write_to_pty_ns=rendered-sent,
                         fixture_write_to_observer_ns=decoded-sent if peer else None,fixture_write_to_terminal_ns=terminal-sent if peer else None))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',required=True,type=Path)
    parser.add_argument('--backend',choices=['memory','jsonl','sqlite'],required=True)
    parser.add_argument('--width',type=int,choices=[1,3],required=True)
    parser.add_argument('--rounds',type=int,default=16)
    parser.add_argument('--warm', choices=['visible','ready'], default='visible')
    parser.add_argument('--observer', choices=['peer','none'],default='peer')
    parser.add_argument('--out',required=True,type=Path)
    args = parser.parse_args()
    if not 1 <= args.rounds <= 128: parser.error('rounds must be 1..128')
    binary=args.binary.resolve(strict=True)
    binary_hash=digest(binary)
    with args.out.open('x') as out:
        def emit(obj):
            print(json.dumps(obj),file=out,flush=True)
        emit(dict(binary_sha256=binary_hash,binary_build_provenance='unknown unless independently matched to build receipt',
                  runner_head=git('rev-parse','HEAD').decode(),runner_worktree_dirty=bool(git('status','--porcelain')),clock='monotonic_ns',observer=args.observer,warm_boundary=args.warm,
                  runner_sha256=tree_digest(Path(p).relative_to(ROOT) for p in [__file__,ROOT/'tools/benchmark-harness/replay.py',ROOT/'tools/benchmark-harness/runtime.py',ROOT/'benchmarks/concurrent-turns/waves.py'])))
        run(binary,args.backend,args.rounds,args.width,args.observer=='peer',args.warm,emit)
        assert digest(binary) == binary_hash,'binary changed'
        emit(dict(complete=True,rounds=args.rounds))
if __name__ == '__main__':
    main()
