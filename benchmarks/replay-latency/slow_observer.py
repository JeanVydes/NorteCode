#!/usr/bin/env python3
"""Loopback-only RAEP/SSE slow-reader probe. Emit metrics, never prompt/delta contents."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import socket
import tempfile
import threading
import time
import uuid
from urllib.parse import urlparse

from terminal import Runtime, digest
from autonomous import event_stream

CHUNK = 'x' * 8192
CHUNKS = 96
TURNS = 5
ROTATION_TURNS = 8
SMALL = 'foreground-ok'

class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers['content-length'])))
        busy = any('slow-reader-fixture' in str(m['content']) for m in req['messages'] if m['role'] == 'user')
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        def part(delta, end):
            choice = {'index':0, 'delta':delta, 'finish_reason':end}
            chunk = {'id':'local','object':'chat.completion.chunk','created':1,
                     'model':'replayed','choices':[choice]}
            self.wfile.write(('data: '+json.dumps(chunk)+'\n\n').encode())
        part({'role':'assistant'}, None)
        for i in range(CHUNKS if busy else 1):
            part({'content':CHUNK if busy else SMALL}, None)
            self.wfile.flush()
            if busy:
                if i == 64: self.server.started.set()
                time.sleep(.004)
        part({}, 'stop')
        self.wfile.write(b'data: [DONE]\n\n')

def paused(rt, session):
    addr = urlparse(rt.base)
    conn = http.client.HTTPConnection(addr.hostname, addr.port, timeout=25)
    sock = socket.socket()
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8192)
    sock.settimeout(25)
    sock.connect((addr.hostname, addr.port))
    conn.sock = sock
    conn.request('GET', f'/raep/v1/sessions/{session}/events?mode=observer', headers={'Accept':'text/event-stream'})
    response = conn.getresponse()
    if response.status != 200:
        raise RuntimeError('observer attach failed')
    return conn, response, sock.getsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF)

def frames(stream, session):
    for line in stream:
        if line.startswith(b'data:'):
            event = json.loads(line[5:])
            if event['type'] == 'HELLO': continue
            if event.get('session_id') != session: raise RuntimeError('foreign frame')
            yield event

def stamp(event):
    # Hash the whole durable envelope, not just the user-visible bytes.
    return (event['seq'], event['id'], hashlib.sha256(
        json.dumps(event, sort_keys=True, separators=(',',':')).encode()).hexdigest())


def resumed(rt, session, cursor, terminal, expected, *, rotated=False):
    suffix = [row for row in expected if cursor < row[0] <= terminal]
    if not suffix or suffix[-1][0] != terminal:
        raise RuntimeError('live control has no comparable suffix')
    actual = []
    replay = None
    with event_stream(rt, session, cursor) as reader:
        for event in frames(reader, session):
            if event['payload'].get('code') == 'REPLAY_TRUNCATED':
                raise RuntimeError('reconnected live reader fell behind')
            seq = event.get('seq')
            if seq is None:
                continue
            if seq <= terminal:
                actual.append(stamp(event))
            elif event['type'] == 'SESSION_ATTACHED':
                replay = event['payload'].get('replay')
                break
    if not actual or not replay or replay.get('truncated') is not rotated:
        raise RuntimeError(f'unexpected replay window: cursor={cursor}, metadata={replay}')
    omitted = 0
    if rotated:
        omitted = next((i for i, row in enumerate(suffix) if row[0] == actual[0][0]), 0)
        if omitted == 0:
            raise RuntimeError('rotation did not discard an initial prefix')
    if actual != suffix[omitted:]:
        raise RuntimeError('silent skip, duplicate, foreign or altered replay frame')
    return len(actual), omitted


def turn(rt, session, controller, busy):
    client, stream = controller
    turn_id = str(uuid.uuid4())
    start = time.monotonic_ns()
    if not rt.command(session,'USER_INPUT',{'prompt':'slow-reader-fixture' if busy else 'foreground','queue_policy':'reject'},client,turn_id).get('accepted'):
        raise RuntimeError('admission failed')
    total, h, first, pieces = 0, hashlib.sha256(), None, 0
    trace = []
    for event in frames(stream, session):
        if event.get("seq") is not None:
            if trace and event["seq"] <= trace[-1][0]: raise RuntimeError("duplicate/reordered live sequence")
            trace.append(stamp(event))
        p = event['payload']
        if p.get('code') == 'REPLAY_TRUNCATED': raise RuntimeError('active controller lagged')
        if event.get('turn_id') != turn_id: continue
        if event['type'] == 'TOKEN_DELTA' and p.get('channel','').lower() == 'text':
            data = p['delta'].encode()
            if data: first = first or time.monotonic_ns()
            h.update(data); total += len(data); pieces += 1
        if event['type'] == 'TURN_STATE_CHANGED' and p['state'] in ('COMPLETED','FAILED','STOPPED','CANCELLED'):
            expected = (CHUNK * CHUNKS if busy else SMALL).encode()
            if p['state'] != 'COMPLETED' or first is None or h.digest() != hashlib.sha256(expected).digest():
                raise RuntimeError(dict(busy=busy, terminal=p['state'], bytes_received=total, frames_received=pieces, expected_bytes=len(expected), first_delta_seen=first is not None, end_seq=event.get('seq'), error=p.get('error'), hash_matches=h.digest()==hashlib.sha256(expected).digest()))
            return {'first_ns':first-start,'terminal_ns':time.monotonic_ns()-start,
                    'bytes':total,'deltas':pieces,'terminal_seq':event['seq'],'trace':trace}
    raise RuntimeError('controller closed')

def sample(binary, backend, *, rotated=False):
    turns = ROTATION_TURNS if rotated else TURNS
    with tempfile.TemporaryDirectory(prefix='norte-sse-pressure-') as tmp, ExitStack() as stack:
        fixture = ThreadingHTTPServer(('127.0.0.1',0),Fixture)
        fixture.started = threading.Event()
        stack.callback(fixture.server_close)
        stack.callback(fixture.shutdown)
        threading.Thread(target=fixture.serve_forever,daemon=True).start()
        rt = Runtime(str(binary), Path(tmp), backend, fixture, 'fixture.txt', 'unused')
        rt.env['NORTE_CODE_REPLAY_CAPACITY'] = '16'
        stack.callback(rt.stop)
        rt.start()
        def new(): return rt.api('sessions',{'agent_id':'norte-code','title':'slow reader fixture'})['session_id']
        busy, quiet = new(), new()
        busy_client, quiet_client = [stack.enter_context(rt.controller(s)) for s in (busy,quiet)]
        conn, stalled, window = paused(rt,busy)
        stack.callback(conn.close); stack.callback(stalled.close)
        def background_turns():
            trace, terminals, chunks, total = [], [], 0, 0
            start = time.monotonic_ns()
            first = None
            for _ in range(turns):
                result = turn(rt,busy,busy_client,True)
                if first is None:
                    first = result['first_ns']
                terminal = result['terminal_seq']
                if trace and result['trace'][0][0] <= trace[-1][0]:
                    raise RuntimeError('cursor went backwards across turns')
                trace.extend(result['trace'])
                terminals.append(terminal)
                chunks += result['deltas']
                total += result['bytes']
            if total != len(CHUNK) * CHUNKS * turns or chunks != CHUNKS * turns:
                raise RuntimeError('busy workload has incorrect total bytes or deltas')
            return dict(trace=trace, turns_completed=turns, terminal_seqs=terminals,
                        bytes=total, deltas=chunks, terminal_seq=terminals[-1],
                        first_ns=first, terminal_ns=time.monotonic_ns()-start)
        with ThreadPoolExecutor(max_workers=1) as pool:
            background = pool.submit(background_turns)
            if not fixture.started.wait(12): raise RuntimeError('fixture did not stream')
            foreground = turn(rt,quiet,quiet_client,False)
            if background.done(): raise RuntimeError('foreground missed the contention interval')
            noisy = background.result(timeout=95)
        noisy_trace, healthy_trace = noisy.pop('trace'), foreground.pop('trace')
        # A fresh observer must reconstruct even the healthy peer's exact final frame.
        healthy_replayed, _ = resumed(rt,quiet,healthy_trace[-2][0],foreground['terminal_seq'],healthy_trace)
        ref = {row[0]:row for row in noisy_trace}
        first_live = noisy_trace[0][0]
        last = 0
        for event in frames(stalled,busy):
            if event['payload'].get('code') == 'REPLAY_TRUNCATED':
                lost = event['payload']['details']['lost']
                if not isinstance(lost,int) or lost <= 0 or event.get('seq') is not None or last < first_live:
                    raise RuntimeError('invalid or unanchored lag marker')
                replayed, evicted = resumed(rt,busy,last,noisy['terminal_seq'],noisy_trace, rotated=rotated)
                return dict(backend=backend, foreground=foreground, busy=noisy,
                            slow_lost=lost, slow_last_seq=last, receive_buffer_bytes=window,
                            healthy_replayed=healthy_replayed, exact_suffix_frames=replayed,
                            replay_prefix_evicted=evicted,
                            healthy_completed_before_busy=True, passed=True)
            if event.get('seq') is not None:
                seq = event['seq']
                if seq >= first_live and (seq not in ref or stamp(event) != ref[seq]):
                    raise RuntimeError('slow pre-gap frame does not match healthy control')
                if last and seq >= first_live and any(last < row[0] < seq for row in noisy_trace):
                    raise RuntimeError('silent loss before lag notification')
                last = seq
            if last >= noisy['terminal_seq']:
                raise RuntimeError('TCP pressure did not induce explicit lag')
        raise RuntimeError('no explicit lag witness')

if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--binary',type=Path,required=True)
    ap.add_argument('--backend',choices=['memory','jsonl','sqlite'],default='memory')
    ap.add_argument('--expect-rotation', action='store_true',
                    help='require a truncated and validated retained JSONL suffix')
    opts = ap.parse_args()
    if opts.expect_rotation and opts.backend != 'jsonl':
        ap.error('--expect-rotation requires --backend jsonl')
    binary = opts.binary.resolve(strict=True)
    print(json.dumps(dict(binary_sha256=digest(binary),**sample(binary, opts.backend, rotated=opts.expect_rotation))))
