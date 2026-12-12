#!/usr/bin/env python3
"""Third-party bookmark via a private real service. No provider, user profile or secrets from disk."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
import itertools
import json
from pathlib import Path
import re
import secrets
import shutil
import sys
from tempfile import TemporaryDirectory
import time
import urllib.error
import urllib.request
import uuid

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tools/benchmark-harness'))
from replay import Replay
from runtime import Runtime, save
from run import digest

NAME = 'public-bookmark'
GRANTS = ['read_history', 'observe_session', 'read_state', 'write_state', 'run_session_tool']
HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}))


class BookmarkReplay(Replay):
    expected = None

    def select_reply(self, payload, user, last):
        functions = [tool['function'] for tool in payload.get('tools', [])]
        names = {f['name'] for f in functions}
        official = [m.get('content') for m in payload.get('messages', [])
                    if m.get('role') in ('system', 'developer')]
        official.extend(f.get('description', '') for f in functions)
        markers = ("Replace this session's visible task checklist.",
                   "Create and manage durable Markdown plans for substantial work")
        # Fail the parent CLI's expected reply on *every* request, including the plain
        # source turn, tool continuation and fresh service with the fixture removed.
        if names.intersection({'todo', 'plan'}):
            return {'content': 'unexpected-legacy-product-tool'}, 'stop'
        if any(marker in json.dumps(official, ensure_ascii=False) for marker in markers):
            return {'content': 'unexpected-legacy-product-prompt'}, 'stop'
        matches = [f for f in functions if f['name'] == 'bookmark_read']
        if 'BOOKMARK_UNAVAILABLE' in user:
            return {'content': 'not-installed' if not matches else 'unexpected-tool'}, 'stop'
        if 'BOOKMARK_READ' not in user:
            return super().select_reply(payload, user, last)
        if last['role'] == 'tool':
            ok = last.get('tool_call_id') == 'read-bookmark' and self.expected in str(last['content'])
            return {'content': 'model-bookmark-verified' if ok else 'wrong-bookmark'}, 'stop'
        if len(matches) != 1 or 'expected_revision' not in matches[0]['parameters']['properties']:
            return {'content': 'missing-typed-tool'}, 'stop'
        return {'tool_calls': [{'index': 0, 'id': 'read-bookmark', 'type': 'function',
                 'function': {'name': 'bookmark_read', 'arguments': '{"expected_revision":1}'}}]}, 'tool_calls'


class SignedRuntime(Runtime):
    """Generate credentials for this temp service only; never read a user's configured token."""
    def start(self):
        super().start()
        path = self.config / 'cli.json'
        save(path, dict(json.loads(path.read_text()), service_auth=self.env['NORTE_CODE_AUTH_TOKEN']))

    def headers(self):
        return {'authorization': 'Bearer ' + self.env['NORTE_CODE_AUTH_TOKEN']}

    def api(self, path, body=None, identity=None):
        headers = dict(self.headers(), **{'content-type': 'application/json'})
        if identity:
            headers['x-norte-client-id'] = identity
        route = self.base + '/raep/v1/' + path
        req = urllib.request.Request(route, data=None if body is None else json.dumps(body).encode(), headers=headers)
        with HTTP.open(req, timeout=10) as response:
            return json.load(response)


@contextmanager
def controller(rt, session, agent='norte-code', *, client=None, takeover=False):
    client = client or str(uuid.uuid4())
    replace = str(takeover).lower()
    url = f'{rt.base}/raep/v1/sessions/{session}/events?mode=controller&takeover={replace}&agent_id={agent}&client_id={client}'
    headers = {**rt.headers(), 'accept': 'text/event-stream', 'x-norte-client-id': client, 'x-norte-approval-review': 'interactive'}
    with HTTP.open(urllib.request.Request(url, headers=headers), timeout=12) as lease:
        # This transient credential never leaves this isolated service or enters a result file.
        proof = lease.headers['x-norte-approval-controller']
        if not proof:
            raise RuntimeError('fixture controller was not established')
        yield Session(rt, session, client, proof)


class ActionError(Exception):
    pass


class Session:
    def __init__(self, rt, sid, client, proof):
        self.rt, self.sid, self.client, self.proof = rt, sid, client, proof
        self.counter = itertools.count(1)

    def action(self, *args, name=NAME, ticket=None, presented=False):
        request = str(uuid.uuid4())
        number = next(self.counter)
        body = dict(version='1.0', id=request, session_id=self.sid, timestamp=0, type='norte_code.command',
                    payload=dict(request_id=number, kind=(dict(type='activate_plugin_action', session=self.sid, ticket=ticket)
                            if ticket else dict(type='run_command', session=self.sid, command=name, arguments=list(args)))))
        url = f'{self.rt.base}/raep/v1/sessions/{self.sid}/commands'
        headers = {**self.rt.headers(), 'content-type': 'application/json', 'x-norte-client-id': self.client,
                   'x-norte-approval-controller': self.proof}
        start = time.monotonic_ns()
        try:
            with HTTP.open(urllib.request.Request(url, data=json.dumps(body).encode(), headers=headers), timeout=12) as res:
                response = json.load(res)
        except urllib.error.HTTPError as error:
            with error:
                raise ActionError(str(error.code)) from None
        for frame in response['events']:
            canonical = frame.get('payload', {})
            if canonical.get('event') == 'plugin_command_completed' and canonical.get('command') == name:
                if frame.get('seq') is not None or frame.get('session_id') != self.sid or frame.get('ref') != request:
                    raise RuntimeError('action result is not private and correlated to its request')
                self.rt.sample_action(name, args[0] if name == NAME and args else None, time.monotonic_ns() - start)
                return canonical if presented else canonical['message']
        raise ActionError('no private action result')


def registered_commands(rt):
    body = dict(id=str(uuid.uuid4()), version='1.0', type='norte_code.command', timestamp=0,
                session_id='', payload=dict(request_id=1, kind=dict(type='list_plugins')))
    frames = rt.api('commands', body)['events']
    plugins, = [f['payload']['plugins'] for f in frames if f.get('payload', {}).get('event') == 'plugin_list']
    return {cmd['name'] for plugin in plugins if plugin['loaded'] and plugin['enabled']
            for cmd in plugin.get('commands', [])}


def original_items(rt, session):
    result = rt.command(session.sid, 'HISTORY_GET', {'limit': 64, 'include_rewound': False}, session.client)
    page, = [f['payload'] for f in result['events'] if f['type'] == 'HISTORY_PAGE']
    assert not page.get('has_more'), 'fixture history exceeded a single bounded page'
    return page['items']


def run(binary, library, backend, emit, preview, terminal=False):
    with TemporaryDirectory(prefix='norte-extension-') as name, ExitStack() as cleanup:
        root = Path(name)
        replay = BookmarkReplay()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), root, backend, replay, 'fixture.txt', 'unused')
        rt.sample_action = lambda name, operation, elapsed: emit('action_roundtrip', action=name, operation=operation, elapsed_ns=elapsed)
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        plugin_dir = root / 'plugins'
        plugin_dir.mkdir()
        shutil.copyfile(library, plugin_dir / (NAME + library.suffix))
        if preview:
            shutil.copyfile(preview, plugin_dir / ('context-compaction' + preview.suffix))
        rt.env['NORTE_CODE_PLUGINS'] = str(plugin_dir)
        service = rt.config / 'service.json'
        cfg = json.loads(service.read_text())
        cfg['plugin_composition'] = {'bundled': [], 'strategies': {'tool.bookmark_read': NAME}}
        cfg['agents'][0]['plugins'] = {NAME: {'capabilities': GRANTS}}
        if preview:
            cfg['agents'][0]['plugins']['context-compaction'] = {'capabilities': ['read_history']}
        cfg['agents'].append(dict(cfg['agents'][0], id='bookmark-no-grant', plugins={}))
        save(service, cfg)
        cleanup.callback(rt.stop)
        rt.start()

        def new(agent='norte-code'):
            return rt.api('sessions', {'agent_id': agent, 'title': 'bookmark fixture'})['session_id']

        sid = new()
        assert rt.cli('--session-id', sid, '--timeout', '8', '-p', 'BENCH_PLAIN') == 'bench-ok'
        with controller(rt, sid) as session:
            assert session.action('get') == 'bookmark revision=0 absent'

            if preview:
                rendered = session.action(name='context-preview')
                assert re.fullmatch(r'Preview only: 0 eligible result part\(s\), .+No projection activated\.', rendered)
                assert 'BENCH_PLAIN' not in rendered and 'bench-ok' not in rendered
                emit('read_only_compaction_preview')
            with ThreadPoolExecutor(max_workers=2) as pool:
                attempts = [pool.submit(session.action, 'save', '0') for _ in range(2)]
                results = [attempt.result(timeout=15) for attempt in attempts]
            conflicts = [reply for reply in results if reply == 'bookmark conflict revision=1']
            assert len(conflicts) == 1, 'expected one typed CAS conflict, not a generic failure'
            winner, = [reply for reply in results if reply != conflicts[0]]
            assert re.fullmatch(r'bookmark revision=1 sequence=[0-9]+ item=.+', winner), 'wrong state schema or revision'
            assert session.action('get') == winner, 'winner was not persisted'
            emit('one_cas_winner')
            receipt = session.action('get', presented=True)['presentation']
            assert receipt['view']['title'] == 'Session bookmark'
            assert receipt['view']['content'][0]['items'] == [winner]
            offer, = receipt['actions']
            assert offer['label'] == 'Refresh bookmark'
            assert session.action(ticket=offer['ticket']) == winner
            try:
                session.action(ticket=offer['ticket'])
            except ActionError as error:
                assert str(error) == '403'
            else:
                raise AssertionError('private action ticket was reusable')
            emit('view_and_one_use_action')
        replay.expected = winner
        assert rt.cli('--session-id', sid, '--timeout', '12', '-p', 'BOOKMARK_READ') == 'model-bookmark-verified'
        emit('model_read_cas_winner')
        with controller(rt, new()) as other:
            assert other.action('get') == 'bookmark revision=0 absent', 'bookmark crossed session boundary'
        emit('independent_namespace')
        denied = new('bookmark-no-grant')
        with controller(rt, denied, 'bookmark-no-grant') as restricted:
            try:
                restricted.action('get')
            except ActionError as error:
                assert str(error) == '403', 'missing grant must be an explicit denial'
            else:
                raise AssertionError('manifest declaration alone granted state access')
        emit('profile_denied_without_grant')
        rt.stop()
        rt.start()
        ids = {s['session_id'] for s in rt.api('sessions')['sessions']}
        if backend == 'memory':
            assert sid not in ids
            with controller(rt, new()) as fresh:
                assert fresh.action('get') == 'bookmark revision=0 absent'
        else:
            assert sid in ids
        # A fresh service and a no-lease session allow the actual CLI to negotiate its own controller.
        target = new() if backend == 'memory' else sid
        actual = rt.cli('service', 'plugins', '--live', 'run', '--session', target, NAME, 'get')
        expected = 'bookmark revision=0 absent' if backend == 'memory' else winner
        assert actual == expected, 'actual CLI did not receive private scoped state'
        emit('cli_action_after_restart')
        assert len(replay.calls) == 3, 'expected only source turn and one model tool round trip'
        # Restart boundaries, not a claim about hot revocation or in-flight callbacks.
        from context_projection import sequential_controller
        from bookmark import ActionError as ScopedActionError
        assert NAME in registered_commands(rt)
        if backend != 'memory':
            with sequential_controller(rt, sid) as live:
                retained = original_items(rt, live)
                assert 'model-bookmark-verified' in json.dumps(retained)
        if terminal:
            sys.path.insert(0, str(ROOT / 'benchmarks/replay-latency'))
            from autonomous import CheckedScreen, wait_for
            interface = rt.config / 'cli.json'
            save(interface, dict(json.loads(interface.read_text()), interactive_tool_review=True))
            screen = CheckedScreen(binary, rt, root)
            try:
                screen.draft()
                screen.run('send-keys', '-t', 'probe', '-l', '/open '+sid)
                wait_for(lambda: ' · '+sid[:8] in screen.run('capture-pane', '-p', '-t', 'probe').decode(),
                         'session suggestion')
                screen.run('send-keys', '-t', 'probe', 'Enter')
                screen.expect('model-bookmark-verified')
                screen.submit('/plugin run public-bookmark get')
                wait_for(lambda: all(label in screen.run('capture-pane', '-p', '-t', 'probe').decode()
                                     for label in ('Session bookmark', 'bookmark revision=1')), 'bookmark private view')
            finally:
                screen.stop()
            emit('terminal_view')
        rt.stop()
        installed_path = plugin_dir / (NAME + library.suffix)
        installed_path.unlink()
        cfg['plugin_composition']['strategies'] = {}
        cfg['agents'][0]['plugins'].pop(NAME)
        save(service, cfg)
        rt.start()
        assert NAME not in registered_commands(rt)
        removed_sid = new() if backend == 'memory' else sid
        with sequential_controller(rt, removed_sid) as removed:
            if backend != 'memory':
                assert original_items(rt, removed) == retained
            def rejection(command, *args):
                try:
                    removed.action(*args, name=command)
                except ScopedActionError as error:
                    return str(error)
                raise AssertionError('absent command unexpectedly executed')
            absent_status = rejection('unregistered-control', 'get')
            # With an empty native registry the current host maps UnknownCommand to HTTP 503.
            # Do not conflate it with the 403 permission test for a resident plugin above.
            assert absent_status == ('403' if preview else '503')
            assert rejection(NAME, 'get') == rejection(NAME, 'save', '1') == absent_status
        assert rt.cli('--session-id', removed_sid, '--timeout', '12', '-p', 'BOOKMARK_UNAVAILABLE') == 'not-installed'
        assert len(replay.calls) == 4
        if backend != 'memory':
            with sequential_controller(rt, removed_sid) as removed:
                after_absent_turn = original_items(rt, removed)
                assert len(after_absent_turn) > len(retained)
        emit('removed_command_and_tool_absent', absent_command_http=int(absent_status))
        rt.stop()
        shutil.copyfile(library, installed_path)
        assert digest(installed_path) == digest(library)
        cfg['plugin_composition']['strategies'] = {'tool.bookmark_read': NAME}
        cfg['agents'][0]['plugins'][NAME] = {'capabilities': GRANTS}
        save(service, cfg)
        rt.start()
        assert NAME in registered_commands(rt)
        if backend == 'memory':
            assert sid not in {row['session_id'] for row in rt.api('sessions')['sessions']}
            with sequential_controller(rt, new()) as fresh:
                assert fresh.action('get') == 'bookmark revision=0 absent'
            emit('reinstall_memory_is_fresh')
        else:
            with sequential_controller(rt, sid) as recovered:
                assert original_items(rt, recovered) == after_absent_turn
                assert recovered.action('get') == winner
                assert recovered.action('save','0') == 'bookmark conflict revision=1'
                assert recovered.action('get') == winner
                assert original_items(rt, recovered) == after_absent_turn
            assert rt.cli('--session-id', sid, '--timeout', '12', '-p', 'BOOKMARK_READ') == 'model-bookmark-verified'
            assert len(replay.calls) == 6
            emit('reinstall_same_session_state_and_history')
        emit('restart_verified')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--fixture', type=Path, required=True)
    parser.add_argument('--preview', type=Path, help='optional independently built context-compaction library')
    parser.add_argument('--backend', choices=['sqlite', 'jsonl', 'memory'], required=True)
    parser.add_argument('--terminal', action='store_true', help='verify the private view in a real tmux TUI after restart')
    args = parser.parse_args()
    if args.terminal and args.backend == 'memory':
        parser.error('the terminal restart witness requires durable storage')
    binary, fixture = (p.resolve(strict=True) for p in (args.binary, args.fixture))
    preview = args.preview.resolve(strict=True) if args.preview else None
    paths = [binary, fixture, Path(__file__)] + [p for p in (preview,) if p]
    hashes = [digest(p) for p in paths]
    def emit(stage, **fields):
        print(json.dumps(dict(stage=stage, backend=args.backend, cli_sha256=hashes[0], **fields,
                              plugin_sha256=hashes[1], runner_sha256=hashes[2], preview_sha256=digest(preview) if preview else None)), flush=True)
    emit('inputs')
    run(binary, fixture, args.backend, emit, preview, args.terminal)
    assert [digest(p) for p in paths] == hashes
    emit('complete')


if __name__ == '__main__':
    main()
