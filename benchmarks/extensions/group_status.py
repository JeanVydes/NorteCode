#!/usr/bin/env python3
"""Observe a settled child and an unknown key through the stock CLI and bundled policy."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory

from bookmark import SignedRuntime, digest, save
from child_messages import KEY, OWNER, READY, MessageReplay, wait_initial_settlement


class GroupReplay(MessageReplay):
    def select_reply(self, payload, user, last):
        if payload['model'] == 'child-model' or self.steps < 2:
            return super().select_reply(payload, user, last)
        self.steps += 1
        if self.steps in (4, 5):
            assert last['role'] == 'tool', last
            self.results.append(last['content'])
        if self.steps == 5:
            return {'content': 'group-observed'}, 'stop'
        keys = ['unclaimed', KEY] if self.steps == 3 else [KEY, 'unclaimed']
        args = dict(operation='group_status', keys=keys, condition='any' if self.steps == 3 else 'all')
        action = dict(index=0, id=f'group-{self.steps}', type='function',
                      function=dict(name='child_work', arguments=json.dumps(args)))
        return {'tool_calls': [action]}, 'tool_calls'


def run(binary):
    with TemporaryDirectory(prefix='norte-group-') as tmp, ExitStack() as cleanup:
        replay = GroupReplay()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), Path(tmp), 'sqlite', replay, 'unused.txt', 'fixture')
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        service = rt.config / 'service.json'
        cfg = json.loads(service.read_text())
        cfg['plugin_composition'] = {'bundled': [OWNER]}
        cfg['agents'][0].update(delegates=['qa-child'], max_iterations=6,
                                approvals={'allow': ['child_work']}, plugins={
                                    OWNER: {'capabilities': ['run_session_tool', 'supervise_jobs']}})
        cfg['agents'].append(dict(id='qa-child', name='Child', default_provider='fixture',
                                  default_model='child-model', max_iterations=2))
        save(service, cfg)
        models = rt.config / 'models.json'
        available = json.loads(models.read_text())
        available['models'].append(dict(available['models'][0], id='child-model'))
        save(models, available)
        cleanup.callback(rt.stop)
        rt.start()
        parent = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'group observation'})['session_id']

        def turn(prompt):
            return rt.cli('--session-id', parent, '--timeout', '15', '-p', prompt)

        assert turn('BENCH_GROUP_SETUP') == READY
        assert replay.child_started.wait(10), 'child did not reach provider'
        children = rt.api(f'sessions/{parent}/children')['children']
        assert len(children) == 1, children
        wait_initial_settlement(rt, parent, children[0]['session_id'])
        assert turn('BENCH_GROUP_READ') == 'group-observed'
        expected = [f'terminal condition met: true\nunclaimed: unknown\n{KEY}: completed',
                    f'terminal condition met: false\n{KEY}: completed\nunclaimed: unknown']
        assert replay.results == expected, replay.results
        assert len(replay.child_received) == 1
        return dict(sha256=digest(binary), parent_requests=replay.steps, child_requests=1,
                    observations=replay.results)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, required=True)
    print(json.dumps(run(parser.parse_args().binary.resolve(strict=True))))
