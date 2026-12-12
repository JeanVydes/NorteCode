"""An isolated, foreground Norte Code instance. Never contacts a real provider."""
import contextlib, json, os, signal, subprocess, time, urllib.request, uuid
from pathlib import Path

def save(path, value):
    path.write_text(json.dumps(value, indent=2) + '\n')

class Runtime:

    def __init__(self, binary, root, backend, replay, fixture, value):
        self.binary, self.root, self.backend = (binary, root, backend)
        self.workspace = root / 'repo'
        self.workspace.mkdir()
        self.config = root / 'config' / 'norte-code'
        self.config.mkdir(parents=True)
        (self.workspace / fixture).write_text(value + '\n')
        self.ready = root / 'ready'
        self.env = {'HOME': str(root), 'PATH': os.defpath, 'XDG_CONFIG_HOME': str(root / 'config'), 'XDG_DATA_HOME': str(root / 'data'), 'XDG_CACHE_HOME': str(root / 'cache'), 'XDG_STATE_HOME': str(root / 'state'), 'NORTE_CODE_READY_FILE': str(self.ready), 'TERM': 'xterm-256color', 'LANG': 'C.UTF-8', 'NO_PROXY': '*', 'TOKIO_WORKER_THREADS': '2'}
        self.env.update({key: 'http://127.0.0.1:1' for key in ('HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY')})
        self.env['NO_PROXY'] = '127.0.0.1,localhost'
        save(self.config / 'providers.json', {'providers': {'fixture': {'name': 'Fixture', 'wires': [{'api': f'http://127.0.0.1:{replay.server_port}/v1', 'schema': 'openai'}]}}})
        save(self.config / 'models.json', {'models': [{'id': 'replayed', 'provider_id': 'fixture', 'name': 'Replay', 'limit': {'context': 32000, 'output': 1000}, 'modalities': {'input': ['text'], 'output': ['text']}, 'supported_params': ['tools']}]})
        save(self.config / 'service.json', {'version': 1, 'default_agent': 'norte-code', 'agents': [{'id': 'norte-code', 'name': 'Bench', 'default_provider': 'fixture', 'default_model': 'replayed', 'max_iterations': 4, 'retry': {'max_attempts': 1}, 'approvals': {'allow': ['read', 'write']}}]})
        self.proc = None

    def start(self, service_command=None, *, service_env=None):
        self.ready.unlink(missing_ok=True)
        self.log = open(self.root / 'service.log', 'ab')
        command = service_command or [self.binary, 'service', 'serve', '--bind', '127.0.0.1:0', '--backend', self.backend, '--data-dir', str(self.root / 'store')]
        self.proc = subprocess.Popen(command, cwd=self.workspace, env={**self.env, **(service_env or {})}, stdout=self.log, stderr=self.log, start_new_session=True)
        limit = time.monotonic() + 25
        while time.monotonic() < limit and self.proc.poll() is None:
            if self.ready.exists() and self.ready.read_text().strip():
                self.base = 'http://' + self.ready.read_text().strip()
                save(self.config / 'cli.json', {'service_url': self.base, 'agent_id': 'norte-code', 'service_type': 'remote'})
                return
            time.sleep(0.025)
        raise RuntimeError('service not ready: ' + (self.root / 'service.log').read_text()[-1000:])

    def stop(self):
        if self.proc is not None:
            if self.proc.poll() is None:
                os.killpg(self.proc.pid, signal.SIGTERM)
                try:
                    self.proc.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    os.killpg(self.proc.pid, signal.SIGKILL)
                    self.proc.wait(timeout=3)
            self.log.close()
            self.proc = None

    @contextlib.contextmanager
    def controller(self, session):
        identity = str(uuid.uuid4())
        url = f'{self.base}/raep/v1/sessions/{session}/events?agent_id=norte-code&mode=controller&client_id={identity}'
        req = urllib.request.Request(url, headers={'x-norte-client-id': identity, 'accept': 'text/event-stream'})
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=10) as stream:
            yield (identity, stream)

    def command(self, session, kind, payload, identity, turn_id=None):
        frame = {'version': '1.0', 'id': str(uuid.uuid4()), 'session_id': session, 'timestamp': 0, 'type': kind, 'payload': payload}
        if turn_id:
            frame['turn_id'] = turn_id
        return self.api('sessions/' + session + '/commands', frame, identity)

    def api(self, path, body=None, identity=None):
        req = urllib.request.Request(self.base + '/raep/v1/' + path, data=None if body is None else json.dumps(body).encode(), headers={'content-type': 'application/json', **({'x-norte-client-id': identity} if identity else {})})
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=10) as res:
            return json.load(res)

    def cli(self, *args):
        p = subprocess.run([self.binary, *args], env=self.env, cwd=self.workspace, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=18)
        if p.returncode:
            raise RuntimeError(p.stderr[-450:])
        return p.stdout.strip()
