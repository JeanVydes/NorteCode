#!/usr/bin/env python3
"""Inspect authorized prompt guidance across the CLI, tool rounds and a restart."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory

from bookmark import SignedRuntime, digest, save
from context_projection import FIXTURE_TEXT, SOURCE, Witness, sequential_controller

PLUGIN = 'prompt-guidance'
GRANT = 'contribute_prompt'
GUIDANCE = 'Separate verified findings from assumptions, and say what remains unverified.'
FIRST = 'BENCH_CONTEXT_GREP'
SECOND = 'BENCH_PROMPT_STABILITY'
AFTER = 'BENCH_PROMPT_AFTER_REVOKE'


def run(binary, turns=False):
    plugin, grant = ('turn-guidance', 'compose_turn_prompt') if turns else (PLUGIN, GRANT)
    with TemporaryDirectory(prefix='norte-prompt-guidance-') as folder, ExitStack() as cleanup:
        replay = Witness()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), Path(folder), 'sqlite', replay, 'fixture.txt', FIXTURE_TEXT)
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        service = rt.config / 'service.json'
        cfg = json.loads(service.read_text())
        cfg['plugin_composition'] = {'bundled': [plugin]}
        agent = cfg['agents'][0]
        agent['approvals']['allow'].append('grep')
        agent['plugins'] = {plugin: {'capabilities': [grant]}}
        save(service, cfg)
        cleanup.callback(rt.stop)
        rt.start()
        sid = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'prompt guidance'})['session_id']

        def cli(text):
            return rt.cli('--session-id', sid, '--timeout', '12', '-p', text)

        def canonical():
            with sequential_controller(rt, sid) as controller:
                result = rt.command(sid, 'HISTORY_GET', {'limit': 64, 'include_rewound': False},
                                    controller.client)
            return next(frame['payload']['items'] for frame in result['events']
                        if frame['type'] == 'HISTORY_PAGE')

        if turns:
            from turn_guidance import exercise
            def replace(active_plugin, active_grant):
                rt.stop()
                cfg['plugin_composition']['bundled'] = [active_plugin]
                agent['plugins'] = {active_plugin: {'capabilities': [active_grant]}}
                save(service, cfg)
                rt.start()
            return exercise(binary, replay, cli, canonical, replace)

        assert cli(FIRST) == SOURCE
        assert cli(SECOND) == 'bench-ok'
        assert len(replay.requests) == 3, len(replay.requests)
        assert replay.requests[1][-1]['role'] == 'tool'
        before = canonical()
        durable = json.dumps(before)
        assert GUIDANCE not in durable and FIRST in durable and SECOND in durable

        # Keep the plugin loaded and change only the profile's capability after restart.
        rt.stop()
        agent['plugins'][PLUGIN]['capabilities'] = []
        save(service, cfg)
        rt.start()
        assert canonical() == before
        assert cli(AFTER) == 'bench-ok'
        assert len(replay.requests) == 4, len(replay.requests)
        assert GUIDANCE not in json.dumps(canonical())
        assert GUIDANCE not in json.dumps(replay.requests[3])

        def privileged(messages):
            return [msg for msg in messages if msg['role'] in ('system', 'developer')]

        host = privileged(replay.requests[3])
        assert host, 'missing host instructions'
        guidance = []
        for messages in replay.requests[:3]:
            assert privileged(messages) == host
            rows = [msg for msg in messages if GUIDANCE in json.dumps(msg)]
            assert len(rows) == 1 and rows[0]['role'] == 'user', rows
            encoded = json.dumps(rows[0])
            assert encoded.index('[Optional extension guidance from prompt-guidance]') < encoded.index(GUIDANCE)
            assert encoded.index(GUIDANCE) < encoded.index(FIRST), rows
            guidance.append(rows[0])
        assert guidance[0] == guidance[1] == guidance[2], guidance
        return {'backend': 'sqlite', 'provider_calls': 4, 'tool_round': True,
                'host_instructions_unchanged': True, 'canonical_history_unchanged': True,
                'denied_after_restart': True, 'sha256': digest(binary)}


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--turns', action='store_true', help='Exercise conditional milestones instead of static guidance')
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(strict=True), args.turns)))
