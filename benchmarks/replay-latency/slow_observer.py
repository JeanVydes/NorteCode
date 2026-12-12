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

CHUNK = 'x' * 8192
CHUNKS = 768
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

def turn(rt, session, controller, busy):
    client, stream = controller
    turn_id = str(uuid.uuid4())
    start = time.monotonic_ns()
    if not rt.command(session,'USER_INPUT',{'prompt':'slow-reader-fixture' if busy else 'foreground','queue_policy':'reject'},client,turn_id).get('accepted'):
        raise RuntimeError('admission failed')
    total, h, first, pieces = 0, hashlib.sha256(), None, 0
    for event in frames(stream, session):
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
                raise RuntimeError('terminal/output mismatch')
            return {'first_ns':first-start,'terminal_ns':time.monotonic_ns()-start,
                    'bytes':total,'deltas':pieces,'terminal_seq':event['seq']}
    raise RuntimeError('controller closed')

def sample(binary, backend):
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
        with ThreadPoolExecutor(max_workers=1) as pool:
            background = pool.submit(turn,rt,busy,busy_client,True)
            if not fixture.started.wait(12): raise RuntimeError('fixture did not stream')
            foreground = turn(rt,quiet,quiet_client,False)
            if background.done(): raise RuntimeError('foreground missed the contention interval')
            noisy = background.result(timeout=25)
        last = 0
        for event in frames(stalled,busy):
            if event.get('seq') is not None: last=event['seq']
            if event['payload'].get('code') == 'REPLAY_TRUNCATED':
                lost = event['payload']['details']['lost']
                if not lost or event.get('seq') is not None: raise RuntimeError('invalid lag marker')
                return {'backend':backend,'foreground':foreground,'busy':noisy,'slow_lost':lost,
                        'slow_last_seq':last,'receive_buffer_bytes':window,'passed':True}
            if last >= noisy['terminal_seq']: break
        raise RuntimeError('paused socket did not demonstrably fill; not a backpressure receipt')

if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--binary',type=Path,required=True)
    ap.add_argument('--backend',choices=['memory','jsonl','sqlite'],default='memory')
    opts = ap.parse_args()
    binary = opts.binary.resolve(strict=True)
    print(json.dumps(dict(binary_sha256=digest(binary),**sample(binary,opts.backend))))
