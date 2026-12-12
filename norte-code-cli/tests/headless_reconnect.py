"""Real CLI + daemon + loopback-only fault injector. No credentials or external model.
Run: python3 -B norte-code-cli/tests/headless_reconnect.py /path/to/norte
"""
from contextlib import ExitStack
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'tools/benchmark-harness'))
from replay import Replay
from runtime import Runtime, save


class Relay(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def forward(self):
        state = self.server
        route = urlsplit(self.path)
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        headers = {k:v for k,v in self.headers.items() if k.lower() not in ('host','connection')}
        if self.command == 'POST' and body:
            frame = json.loads(body)
            state.posts.append((frame.get('type'),frame.get('turn_id')))
        upstream = HTTPConnection('127.0.0.1',state.upstream,timeout=10)
        try:
            upstream.request(self.command,self.path,body,headers)
            reply = upstream.getresponse()
            self.send_response(reply.status)
            self.send_header('Content-Type',reply.getheader('Content-Type','application/json'))
            self.end_headers()
            if not route.path.endswith('/events') or self.command != 'GET':
                self.wfile.write(reply.read())
                return
            state.opens.append((parse_qs(route.query),self.headers.get('Last-Event-ID')))
            attempt = len(state.opens)
            block = []
            while line := reply.readline():
                block.append(line)
                if line.strip(): continue
                raw = b''.join(block)
                block.clear()
                data = next((s[5:] for s in raw.splitlines() if s.startswith(b'data:')),None)
                frame = json.loads(data) if data else {}
                kind = frame.get('type')
                if attempt == 1 and kind == 'USER_INPUT_ACCEPTED' and state.mode != 'partial':
                    state.dropped = frame['seq']
                    if state.mode == 'eof':
                        return
                    # Skipping just the receipt makes the reader see a genuine sequence gap.
                    continue
                if attempt == 2 and kind == 'USER_INPUT_ACCEPTED' and state.mode == 'permanent':
                    continue
                self.wfile.write(raw); self.wfile.flush()
                if frame and attempt == 1 and state.dropped is None and frame.get('seq') is not None:
                    state.cursor = frame['seq']
                if frame and kind in ('USER_INPUT_ACCEPTED','TURN_STATE_CHANGED','TOKEN_DELTA'):
                    state.frames.append((attempt,kind,frame.get('turn_id'),frame['payload'].get('state')))
                if attempt == 1 and state.mode == 'partial' and kind == 'TOKEN_DELTA' and frame['payload'].get('delta') == 'bench-ok':
                    state.dropped = frame['seq']
                    return
                if frame and kind == 'TURN_STATE_CHANGED' and frame['payload'].get('state') == 'COMPLETED':
                    if attempt == 2:
                        state.terminal_recorded.set()
                    return
        except (BrokenPipeError,ConnectionResetError):
            pass
        finally:
            upstream.close()

    do_GET = forward
    do_POST = forward


def await_host_terminal(rt, session, turn, cursor):
    # The permanent gap ends CLI observation, not host execution. The same admitted
    # turn may still be queued; do not count provider calls against the CLI's clock.
    url = f'{rt.base}/raep/v1/sessions/{session}/events?mode=observer&takeover=false'
    request = urllib.request.Request(url, headers={'accept':'text/event-stream','last-event-id':str(cursor)})
    deadline = time.monotonic() + 8
    with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(request,timeout=8) as events:
        for line in events:
            if time.monotonic() >= deadline:
                break
            if not line.startswith(b'data:'):
                continue
            frame = json.loads(line[5:])
            if (frame.get('session_id'),frame.get('turn_id'),frame.get('type')) != (session,turn,'TURN_STATE_CHANGED'):
                continue
            state = frame['payload']['state']
            if state in ('COMPLETED','FAILED','STOPPED','CANCELLED'):
                assert state == 'COMPLETED', (turn,state)
                return frame['seq']
    raise AssertionError(f'daemon did not finish submitted turn {turn}')


def run(binary,mode):
    with tempfile.TemporaryDirectory(prefix='norte-cli-reconnect-') as root, ExitStack() as stack:
        model = Replay()
        stack.callback(model.server_close); stack.callback(model.shutdown)
        rt = Runtime(str(binary),Path(root),'memory',model,'fixture.txt','unused')
        stack.callback(rt.stop); rt.start()
        session = rt.api('sessions',{'agent_id':'norte-code','title':'reconnect'})['session_id']
        relay = ThreadingHTTPServer(('127.0.0.1',0),Relay)
        relay.upstream = urlsplit(rt.base).port
        relay.opens, relay.posts, relay.frames = [], [], []
        relay.terminal_recorded = threading.Event()
        relay.cursor = relay.dropped = None
        relay.mode = mode
        threading.Thread(target=relay.serve_forever,daemon=True).start()
        stack.callback(relay.server_close); stack.callback(relay.shutdown)
        save(rt.config/'cli.json', {'service_url':f'http://127.0.0.1:{relay.server_port}',
             'agent_id':'norte-code','service_type':'remote'})
        result = subprocess.run([str(binary),'-p','BENCH_PLAIN','--session-id',session,'--timeout','6','--stream'],
                                cwd=rt.workspace,env=rt.env,capture_output=True,text=True,timeout=12)
        assert len(relay.opens)==2, (mode,len(relay.opens),result.stderr)
        assert relay.opens[1][0]['mode']==['observer'] and relay.opens[1][0]['takeover']==['false']
        assert relay.cursor is not None and relay.opens[1][1]==str(relay.cursor), (relay.opens,relay.cursor)
        assert sum(k=='SESSION_ATTACH' for k,_ in relay.posts)==1,relay.posts
        turn, = [t for k,t in relay.posts if k=='USER_INPUT']
        assert turn, (mode,relay.posts)
        terminal_seq = None
        if mode=='permanent':
            assert result.returncode != 0 and json.loads(result.stderr)['kind']=='stream', result.stderr
            terminal_seq = await_host_terminal(rt,session,turn,relay.cursor)
        else:
            assert result.returncode==0 and result.stdout=='bench-ok\n', (result.stdout,result.stderr)
            assert any(n==(1 if mode=='partial' else 2) and k=='USER_INPUT_ACCEPTED' and t==turn for n,k,t,_ in relay.frames)
            # CLI can exit immediately after the downstream write, before the relay
            # thread has appended its successful-forward record. Join that observation.
            assert relay.terminal_recorded.wait(4), (mode,turn,relay.frames)
            assert (2,'TURN_STATE_CHANGED',turn,'COMPLETED') in relay.frames
        with model.lock:
            calls = len(model.calls)
        assert calls == 1, (mode,turn,calls,terminal_seq)
        print(json.dumps({'mode':mode,'cursor':relay.cursor,'turn_id':turn,'input_posts':1,
                          'stream_gets':2,'controller_attach_posts':1,'provider_calls':calls,'independent_terminal_seq':terminal_seq,'passed':True}))

if __name__=='__main__':
    for case in ('eof','gap','permanent','partial'):
        run(Path(sys.argv[1]).resolve(strict=True),case)
