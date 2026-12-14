#!/usr/bin/env python3
"""Observe a settled child and an unknown key through the stock CLI and bundled policy."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
import threading
from tempfile import TemporaryDirectory

from bookmark import SignedRuntime, digest, save
from child_messages import KEY, OWNER, READY, TASK, MessageReplay, wait_initial_settlement


class GroupReplay(MessageReplay):
    def select_reply(self, payload, user, last):
        if payload['model'] == 'child-model' or self.steps < 2:
            result = super().select_reply(payload, user, last)
            if payload['model'] == 'child-model' and '_SUCCESSOR' in user:
                self.successor_started.set()
            if payload['model'] == 'child-model' and '_READY_LOW' in user:
                self.ready_started.set()
            return result
        self.steps += 1
        if self.steps in (4, 5, 7, 9, 10, 12, 14, 16):
            assert last['role'] == 'tool', last
            self.results.append(last['content'])
        if self.steps == 5:
            return {'content': 'group-observed'}, 'stop'
        if self.steps in (7, 10):
            return {'content': 'dependency-observed'}, 'stop'
        if self.steps in (12, 14, 16):
            return {'content': 'selection-observed'}, 'stop'
        if self.steps in (11, 13, 15):
            def candidate(key, priority, prerequisites):
                return dict(priority=priority, prerequisites=prerequisites,
                            work=dict(key=key, profile='qa-child', task=TASK + '_' + key.upper(), notify_parent=False))
            candidates = [candidate('blocked_high', 255, ['unclaimed']),
                          candidate('ready_low', 1, [KEY]),
                          candidate('ready_tie', 1, [KEY])]
            args = dict(operation='submit_next', candidates=candidates[:1] if self.steps == 11 else candidates)
        elif self.steps in (3, 4):
            keys = ['unclaimed', KEY] if self.steps == 3 else [KEY, 'unclaimed']
            args = dict(operation='group_status', keys=keys, condition='any' if self.steps == 3 else 'all')
        else:
            assert self.steps in (6, 8, 9), self.steps
            work = dict(key='successor', profile='qa-child', task=TASK + '_SUCCESSOR', notify_parent=False)
            args = dict(operation='submit_after', prerequisites=[KEY, 'unclaimed'] if self.steps == 6 else [KEY],
                        work=work)
        action = dict(index=0, id=f'group-{self.steps}', type='function',
                      function=dict(name='child_work', arguments=json.dumps(args)))
        return {'tool_calls': [action]}, 'tool_calls'


def run(binary):
    with TemporaryDirectory(prefix='norte-group-') as tmp, ExitStack() as cleanup:
        replay = GroupReplay()
        replay.successor_started = threading.Event()
        replay.ready_started = threading.Event()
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
        assert turn('BENCH_DEPENDENCY_BLOCKED') == 'dependency-observed'
        assert replay.results[-1] == 'Prerequisite unclaimed: unknown. No work submitted.', replay.results
        assert [row['session_id'] for row in rt.api(f'sessions/{parent}/children')['children']] == [children[0]['session_id']]
        assert turn('BENCH_DEPENDENCY_ELIGIBLE_AND_REPEAT') == 'dependency-observed'
        assert all(reply.startswith('work=successor state=') for reply in replay.results[-2:]), replay.results
        # The provider sees only a single child call for the two identical eligible submissions.
        assert replay.successor_started.wait(10), 'eligible successor never reached provider'
        assert len(rt.api(f'sessions/{parent}/children')['children']) == 2
        assert len(replay.child_received) == 2
        assert turn('BENCH_ALL_BLOCKED') == 'selection-observed'
        assert replay.results[-1] == 'No candidate is ready. No work submitted.', replay.results
        assert len(rt.api(f'sessions/{parent}/children')['children']) == 2
        assert turn('BENCH_SELECT_READY') == 'selection-observed'
        assert replay.results[-1].startswith('work=ready_low state='), replay.results
        assert replay.ready_started.wait(10)
        assert len(rt.api(f'sessions/{parent}/children')['children']) == 3
        # Restart with the declared job grant withdrawn: no fallback to ordinary child tools.
        rt.stop()
        cfg['agents'][0]['plugins'][OWNER]['capabilities'] = ['run_session_tool']
        save(service, cfg)
        rt.start()
        assert turn('BENCH_GRANT_WITHDRAWN') == 'selection-observed'
        assert 'operation not granted' in replay.results[-1], replay.results
        assert len(rt.api(f'sessions/{parent}/children')['children']) == 3
        assert len(replay.child_received) == 3
        return dict(sha256=digest(binary), parent_requests=replay.steps, child_requests=3,
                    observations=replay.results)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, required=True)
    print(json.dumps(run(parser.parse_args().binary.resolve(strict=True))))
