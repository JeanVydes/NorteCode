"""Local OpenAI-shaped fixture: only transport responses are replayed."""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

class Replay(ThreadingHTTPServer):
    daemon_threads = True

    def plain_reply(self, user):
        return 'bench-ok'

    def select_reply(self, payload, user, last):
        """Override the scripted reply, not the HTTP/SSE transport."""
        finish = 'stop'
        if 'BENCH_WAIT_HEADERS' in user:
            self.waiting.set()
            self.release.wait(12)
        if 'BENCH_REPAIR' in user and last['role'] != 'tool':
            args = {'path': 'calc.py', 'content': 'def triangular(n):\n    return n * (n + 1) // 2\n', 'overwrite': True}
            delta = {'tool_calls': [{'index': 0, 'id': 'bench-write', 'type': 'function', 'function': {'name': 'write', 'arguments': json.dumps(args)}}]}
            finish = 'tool_calls'
        elif 'BENCH_REPAIR' in user:
            delta = {'content': 'patch-applied'}
        elif 'BENCH_READ' in user and last['role'] != 'tool':
            delta = {'tool_calls': [{'index': 0, 'id': 'bench-read', 'type': 'function', 'function': {'name': 'read', 'arguments': json.dumps({'path': self.read_path})}}]}
            finish = 'tool_calls'
        elif last['role'] == 'tool':
            import re
            found = re.search('fixture-value-[0-9a-f]+', str(last['content']))
            delta = {'content': found.group() if found else 'fixture-not-observed'}
        else:
            delta = {'content': self.plain_reply(user)}
        return delta, finish

    def reported_usage(self, _user, _last):
        """Optional measured-usage fixture; omission is the historical default."""
        return None

    def before_text_write(self, text):
        pass

    def __init__(self, read_path='fixture.txt'):
        self.read_path = read_path
        super().__init__(('127.0.0.1', 0), Handler)
        self.waiting = threading.Event()
        self.release = threading.Event()
        self.lock = threading.Lock()
        self.calls = []
        threading.Thread(target=self.serve_forever, daemon=True).start()

class Handler(BaseHTTPRequestHandler):

    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path != '/v1/chat/completions':
            self.send_error(404)
            return
        payload = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        messages = payload['messages']
        user = str(next((m['content'] for m in reversed(messages) if m['role'] == 'user')))
        last = messages[-1]
        with self.server.lock:
            self.server.calls.append({'messages': len(messages), 'request_bytes': int(self.headers['Content-Length']), 'tool_result': last['role'] == 'tool'})
        delta, finish = self.server.select_reply(payload, user, last)
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        try:
            for change, reason in [({'role': 'assistant'}, None), (delta, None), ({}, finish)]:
                chunk = {'id': 'bench-completion', 'object': 'chat.completion.chunk', 'created': 1, 'model': 'replayed', 'choices': [{'index': 0, 'delta': change, 'finish_reason': reason}]}
                if reason is not None and (usage := self.server.reported_usage(user,last)) is not None:
                    chunk['usage'] = usage
                data = ('data: ' + json.dumps(chunk) + '\n\n').encode()
                if 'content' in change:
                    self.server.before_text_write(change['content'])
                self.wfile.write(data)
                if 'BENCH_WAIT_STREAM' in user and change.get('role')=='assistant':
                    self.wfile.flush()
                    self.server.waiting.set()
                    self.server.release.wait(12)
            self.wfile.write(b'data: [DONE]\n\n')
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass
