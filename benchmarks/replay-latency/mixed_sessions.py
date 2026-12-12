#!/usr/bin/env python3
"""Do independent sessions progress while another inference is parked? Actual RAEP, local model."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import threading
import time
import uuid

from autonomous import event_stream
from terminal import Replay, Runtime, digest


class Parked(Replay):
    """Only inference is artificially parked. This does not stall the journal or its disk."""
    def __init__(self):
        self.resume = threading.Event()
        self.entered = threading.Event()
        self.timed_out = False
        self.wrote = {}
        super().__init__()

    def select_reply(self, payload, user, last):
        if 'BG-parked' in user:
            self.entered.set()
            if not self.resume.wait(3):
                self.timed_out = True
            return {'content': 'noise-' + 'x' * 8192}, 'stop'
        return {'content': 'foreground-result'}, 'stop'

    def before_text_write(self, text):
        key = 'background' if text.startswith('noise-') else 'foreground'
        with self.lock:
            self.wrote[key] = time.monotonic_ns()


def turn(rt, session, client_stream, label):
    client, stream = client_stream
    identity = str(uuid.uuid4())
    start = time.monotonic_ns()
    ack = rt.command(session, 'USER_INPUT', {'prompt': label, 'queue_policy': 'reject'}, client, identity)
    if not ack.get('accepted'):
        raise RuntimeError('ordinary turn rejected')
    data, first = [], None
    deadline = time.monotonic() + 12
    for line in stream:
        if time.monotonic() > deadline:
            raise RuntimeError('stream did not finish')
        if not line.startswith(b'data:'):
            continue
        f = json.loads(line[5:])
        if f.get('turn_id') != identity or f.get('session_id') != session:
            continue
        p = f['payload']
        if f['type'] == 'TOKEN_DELTA' and p.get('channel', '').lower() == 'text' and p.get('delta'):
            first = first or time.monotonic_ns()
            data.append(p['delta'])
        if f['type'] == 'TURN_STATE_CHANGED' and p['state'] in ('COMPLETED','CANCELLED','STOPPED','FAILED'):
            end = time.monotonic_ns()
            expected = 'noise-' + 'x' * 8192 if label == 'BG-parked' else 'foreground-result'
            if p['state'] != 'COMPLETED' or ''.join(data) != expected or first is None:
                raise RuntimeError('turn identity, terminal or exact output mismatch')
            return start, first, end
    raise RuntimeError('stream closed without terminal')


def sample(binary, backend, peer, emit):
    with TemporaryDirectory(prefix='norte-mixed-') as tmp, ExitStack() as stack:
        provider = Parked()
        stack.callback(provider.server_close)
        stack.callback(provider.shutdown)
        rt = Runtime(str(binary), Path(tmp), backend, provider, 'fixture.txt', 'unused')
        stack.callback(rt.stop)
        stack.callback(provider.resume.set)
        rt.start()
        def new():
            return rt.api('sessions', {'agent_id':'norte-code','title':'mixed fixture'})['session_id']
        background, foreground = new(), new()
        cs = [stack.enter_context(rt.controller(s)) for s in (background, foreground)]
        if peer != 'none':
            session = background if peer == 'paused-background' else foreground
            # The peer stays attached but does not read the SSE body while work proceeds.
            # A real TCP reader pause is not evidence that receive buffers have filled.
            stack.enter_context(event_stream(rt, session, 0))
        with ThreadPoolExecutor(max_workers=1) as pool:
            blocked = pool.submit(turn, rt, background, cs[0], 'BG-parked')
            if not provider.entered.wait(10):
                raise RuntimeError('background inference never reached barrier')
            try:
                start, first, end = turn(rt, foreground, cs[1], 'FG-small')
                independent = not provider.timed_out
            finally:
                provider.resume.set()
            bstart, _, bend = blocked.result(timeout=12)
        if not bstart < start <= end <= bend or len(provider.calls) != 2 or not independent:
            raise RuntimeError('foreground failed to finish while independent inference was held')
        emit(dict(backend=backend, peer=peer, foreground_terminal_while_background_held=independent,
                  provider_calls=len(provider.calls), foreground_input_to_first_ns=first-start,
                  fixture_write_to_foreground_observer_ns=first-provider.wrote['foreground'],
                  foreground_input_to_terminal_ns=end-start, passed=True))


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',type=Path,required=True)
    parser.add_argument('--backend',choices=['memory','jsonl','sqlite'],required=True)
    parser.add_argument('--iterations',type=int,choices=range(1,33),default=1)
    args=parser.parse_args()
    binary=args.binary.resolve(strict=True)
    signature=digest(binary)
    def emit(row): print(json.dumps(row),flush=True)
    modes=['none','paused-foreground','paused-background']
    emit(dict(binary_sha256=signature, runner_sha256=digest(Path(__file__)),loopback=True,iterations=args.iterations))
    failed=0
    for i in range(args.iterations):
        for mode in modes[i%3:]+modes[:i%3]:
            try: sample(binary,args.backend,mode,lambda r:emit(dict(iteration=i,**r)))
            except (OSError,RuntimeError,ValueError) as exc:
                failed+=1
                emit(dict(iteration=i,backend=args.backend,peer=mode,passed=False,error=type(exc).__name__))
    if failed or digest(binary)!=signature:
        raise SystemExit(1)


if __name__=='__main__':main()
