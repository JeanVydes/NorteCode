#!/usr/bin/env python3
"""Real RAEP host, SDK OTelTransport and client; deterministic local Responses SSE only."""
import argparse
import json
import os
import platform
import sys
import tempfile
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from run import ROOT, digest, git, tree_digest
from runtime import Runtime, save


class Responses(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def event(self, kind, **payload):
        chunk = {'type': 'response.' + kind, **payload}
        self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
        self.wfile.flush()

    def do_POST(self):
        if self.path != '/v1/responses':
            self.send_error(404)
            return
        size = int(self.headers.get('Content-Length', 0))
        if not 0 < size < 1024 * 1024 or not json.loads(self.rfile.read(size)).get('stream'):
            self.send_error(400)
            return
        if 'traceparent' in self.headers or 'tracestate' in self.headers:
            self.send_error(400)
            return
        self.server.calls += 1
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        try:
            self.event('created', response={'id': 'fixture-response', 'status': 'in_progress'})
            time.sleep(.045)
            self.event('reasoning_summary_text.delta', output_index=0, delta='fixture-summary')
            if self.server.case == 'cancel':
                self.server.release.wait(6)
            else:
                time.sleep(.045)
            self.event('output_text.delta', output_index=1, delta='fixture-ok')
            self.event('completed', response={'status': 'completed', 'usage': {}})
        except (BrokenPipeError, ConnectionResetError):
            pass


def probe(rt, case):
    session = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'otel-fixture'})['session_id']
    turn = str(uuid.uuid4())
    with rt.controller(session) as (client, stream):
        start = time.monotonic_ns()
        ack = rt.command(session, 'USER_INPUT', {'prompt': 'fixture', 'queue_policy': 'reject'}, client, turn)
        if not ack.get('accepted'):
            raise ValueError('input was rejected')
        decoded = visible = None
        first_channel = None
        for _ in range(500):
            line = stream.readline()
            if not line:
                break
            if not line.startswith(b'data:'):
                continue
            event = json.loads(line[5:])
            if event.get('turn_id') != turn:
                continue
            payload = event.get('payload', {})
            if event['type'] == 'TOKEN_DELTA' and payload.get('delta'):
                elapsed = (time.monotonic_ns() - start) / 1e6
                channel = payload.get('channel', '').lower()
                if decoded is None:
                    decoded, first_channel = elapsed, channel
                    if case == 'cancel' and not rt.command(session, 'CANCEL_TURN', {}, client, turn).get('accepted'):
                        raise ValueError('cancellation rejected')
                if channel == 'text' and visible is None:
                    if payload['delta'] != 'fixture-ok':
                        raise ValueError('wrong visible text')
                    visible = elapsed
            terminal = payload.get('state')
            if event['type'] == 'TURN_STATE_CHANGED' and terminal in {'COMPLETED', 'CANCELLED', 'FAILED', 'STOPPED'}:
                if first_channel != 'reasoning':
                    raise ValueError('missing preceding nonempty reasoning delta')
                if case == 'cancel':
                    if terminal != 'CANCELLED' or visible is not None:
                        raise ValueError('cancelled turn emitted final answer or wrong terminal')
                elif terminal != 'COMPLETED' or visible is None or visible <= decoded:
                    raise ValueError('answer not observed after reasoning')
                return {'terminal': terminal, 'first_output_channel': first_channel,
                        'first_client_decoded_delta_ms': decoded, 'first_client_visible_text_ms': visible}
    raise ValueError('missing terminal state')


def model_times(rt, case):
    # The existing request ledger measures decoded events at the model layer.
    # Wait for publication rather than conflating a terminal event with a flushed row.
    until = time.monotonic() + 3
    while time.monotonic() < until:
        rows = rt.api('telemetry?limit=3').get('records', [])
        observed = [row for row in rows if row.get('status') != 'reconstructed']
        if observed:
            break
        time.sleep(.01)
    if len(rows) >= 3 or len(observed) != 1:
        raise ValueError('expected one observed row; overflow or ambiguous ledger')
    row = observed[0]
    if row.get('status') != ('cancelled' if case == 'cancel' else 'ok'):
        raise ValueError('wrong measured ledger status')
    decoded, visible = row.get('first_token_ms'), row.get('first_text_ms')
    if decoded is None or (case == 'cancel' and visible is not None):
        raise ValueError('unexpected decoded or visible model phase')
    if case != 'cancel' and (visible is None or visible <= decoded):
        raise ValueError('model did not separate reasoning from visible output')
    return {'decoded_output': decoded, 'visible_text': visible, 'duration': row['duration_ms']}, len(rows) - len(observed)


def sample(cli, host, backend, case, *, configure=None, verify=None):
    with tempfile.TemporaryDirectory(prefix='norte-otel-') as tmp, ThreadingHTTPServer(('127.0.0.1', 0), Responses) as fixture:
        root = Path(tmp)
        fixture.case, fixture.calls, fixture.release = case, 0, threading.Event()
        threading.Thread(target=fixture.serve_forever, kwargs={'poll_interval': .025}, daemon=True).start()
        path = root / 'metrics.json'
        try:
            rt = Runtime(str(cli), root, backend, fixture, 'fixture.txt', 'unused')
            if configure is not None:
                configure(rt)
            providers = rt.config / 'providers.json'
            cfg = json.loads(providers.read_text())
            cfg['providers']['fixture']['wires'][0]['schema'] = 'responses'
            save(providers, cfg)
            try:
                rt.start([str(host), backend, str(root / 'store'), str(path)])
                if verify is not None:
                    verify(rt)
                if case == 'cli':
                    session = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'otel-cli'})['session_id']
                    if rt.cli('-p', 'fixture', '--timeout', '8', '--session-id', session) != 'fixture-ok':
                        raise ValueError('headless CLI returned wrong final answer')
                    row = {'headless_exact_reply': True}
                else:
                    row = probe(rt, case)
                row['model_ledger_ms'], row['reconstructed_rows_excluded'] = model_times(rt, case)
            finally:
                fixture.release.set()
                rt.stop()
            metrics = json.loads(path.read_text())
            if fixture.calls != 1 or any(m['count'] != 1 for m in metrics.values()):
                raise ValueError('expected exactly one measured SDK request')
            if not 0 <= metrics['headers']['seconds'] <= metrics['first_body']['seconds'] <= metrics['total']['seconds']:
                raise ValueError('SDK transport phases out of order')
            return {**row, 'sdk_transport_ms': {k: 1000 * v['seconds'] for k, v in metrics.items()}}
        finally:
            fixture.release.set()
            fixture.shutdown()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--host', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--iterations', type=int, default=3, choices=range(1, 31))
    parser.add_argument('--backends', nargs='+', default=['memory', 'jsonl', 'sqlite'], choices=['memory', 'jsonl', 'sqlite'])
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=False)
    cli, host = args.binary.resolve(strict=True), args.host.resolve(strict=True)
    sources = git('ls-files', '--cached', '--others', '--exclude-standard', '-z', '--',
                  '*.rs', 'Cargo.toml', '**/Cargo.toml', 'Cargo.lock', 'default/*').split(b'\x00')
    save(args.out / 'metadata.json', {'provider': 'scripted Responses over loopback; no live model', 'checkout_head': git('rev-parse', 'HEAD').decode(),
                                     'cli_sha256': digest(cli), 'host_sha256': digest(host), 'sdk_lock_sha256': digest(ROOT / 'Cargo.lock'),
                                     'source_inputs_sha256': tree_digest(os.fsdecode(path) for path in sources if path),
                                     'runner_sha256': tree_digest(path.relative_to(ROOT) for path in Path(__file__).resolve().parent.glob('*.py')), 'platform': platform.platform(), 'iterations': args.iterations,
                                     'backends': args.backends, 'started_utc': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())})
    passed = attempted = 0
    with (args.out / 'samples.jsonl').open('x') as out:
        for i in range(args.iterations):
            for backend in args.backends:
                for case in ('completed', 'cancel', 'cli'):
                    attempted += 1
                    row = {'iteration': i, 'backend': backend, 'case': case}
                    try:
                        row.update(sample(cli, host, backend, case), passed=True)
                        passed += 1
                    except Exception as exc:
                        # Do not archive logs, prompts, generated text or provider errors.
                        row.update(passed=False, failure_type=type(exc).__name__)
                        print(f'{backend}/{case}: {type(exc).__name__}: {exc}', file=sys.stderr)
                    out.write(json.dumps(row) + '\n')
                    out.flush()
    save(args.out / 'summary.json', {'passed': passed, 'attempted': attempted})
    return 0 if passed == attempted else 1


if __name__ == '__main__':
    raise SystemExit(main())
