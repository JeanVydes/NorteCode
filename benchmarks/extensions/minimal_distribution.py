#!/usr/bin/env python3
"""Exercise a stock Norte executable with zero optional application policies."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory

from bookmark import Replay, SignedRuntime, digest, save
from context_projection import sequential_controller
from prompt_guidance import GUIDANCE

FIXTURE = 'fixture-value-72d0fa'
PROMPT = 'BENCH_READ minimal runtime acceptance'


class MinimalReplay(Replay):
    def __init__(self):
        self.requests = []
        super().__init__()

    def select_reply(self, payload, user, last):
        self.requests.append((payload, last))
        return super().select_reply(payload, user, last)


LEGACY_CHILD = {'spawn_agent','list_agents','inspect_agent','message_agent','delete_agent','wait_agent','stop_agent'}


def run(binary, backend, surface="read-only"):
    with TemporaryDirectory(prefix='norte-minimal-') as folder, ExitStack() as cleanup:
        provider = MinimalReplay()
        cleanup.callback(provider.server_close)
        cleanup.callback(provider.shutdown)
        rt = SignedRuntime(str(binary), Path(folder), backend, provider, 'fixture.txt', FIXTURE)
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        service = rt.config / 'service.json'
        cfg = json.loads(service.read_text())
        cfg['plugin_composition'] = {'bundled': []}
        # Exact single permission: the surrounding service never inherits host secrets or approvals.
        profile = cfg['agents'][0]
        profile.update(approvals={'allow': ['read']}, plugins={}, delegates=[])
        if surface == 'read-only':
            profile['tools'] = {'enabled': ['read']}
        else:
            assert 'tools' not in profile  # Intentionally exercise default discovery.
            if surface == 'with-delegate':
                profile['delegates'] = [profile['id']]

        save(service, cfg)
        cleanup.callback(rt.stop)
        rt.start()
        sid = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'minimal runtime'})['session_id']
        assert rt.cli('--session-id', sid, '--timeout', '12', '-p', PROMPT) == FIXTURE
        assert len(provider.requests) == 2, len(provider.requests)
        for request, _ in provider.requests:
            names = {tool['function']['name'] for tool in request.get('tools', [])}
            assert 'read' in names and 'child_work' not in names and 'ask_delegator' not in names, names
            if surface == 'read-only':
                assert names == {'read'}, names
            elif surface == 'with-delegate':
                assert LEGACY_CHILD <= names, names
            else:
                assert not LEGACY_CHILD.intersection(names), names
            assert GUIDANCE not in json.dumps(request['messages'])
        result = provider.requests[1][1]
        assert result['role'] == 'tool' and result['tool_call_id'] == 'bench-read', result
        assert FIXTURE in json.dumps(result), result
        before = history(rt, sid)
        assert PROMPT in json.dumps(before) and FIXTURE in json.dumps(before)
        if backend != 'memory':
            rt.stop()
            rt.start()
            assert history(rt, sid) == before
        return {'backend': backend, 'surface': surface, 'provider_requests': len(provider.requests),
                'authorized_builtin_read': True, 'optional_policy_tools': False,
                'canonical_restart': backend != 'memory', 'sha256': digest(binary)}


def history(rt, sid):
    with sequential_controller(rt, sid) as controller:
        reply = rt.command(sid, 'HISTORY_GET', {'limit': 32, 'include_rewound': False},
                           controller.client)
    return next(frame['payload']['items'] for frame in reply['events'] if frame['type'] == 'HISTORY_PAGE')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--backend', action='append', choices=('memory', 'jsonl', 'sqlite'))
    parser.add_argument('--surface', action='append', choices=('read-only', 'no-delegates', 'with-delegate'))
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    for backend in args.backend or ('memory', 'jsonl', 'sqlite'):
        for surface in args.surface or ('read-only', 'no-delegates', 'with-delegate'):
            print(json.dumps(run(binary, backend, surface)), flush=True)
