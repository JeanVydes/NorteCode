#!/usr/bin/env python3
"""Real CLI model call, private action, scoped presentation and restart of the same checklist."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
import sys
from tempfile import TemporaryDirectory

from bookmark import SignedRuntime, Replay, ROOT, digest, save
sys.path.insert(0, str(ROOT / 'benchmarks' / 'replay-latency'))
from autonomous import CheckedScreen, wait_for

MARKER = 'check-forest-28'
PROMPT = 'Exercise the model checklist function.'
BOARD = {'todos': [{'content': MARKER, 'status': 'in_progress'}]}
PLUGIN = 'task-planning'


class ChecklistReplay(Replay):
    def select_reply(self, payload, user, last):
        if 'Check the ungranted profile.' in user:
            names = [item['function']['name'] for item in payload.get('tools', [])]
            return {'content':'no-task-tool' if 'todo' not in names else 'unauthorized-task-visible'}, 'stop'
        if PROMPT not in user:
            return super().select_reply(payload, user, last)
        if last['role'] == 'tool':
            ok = (last.get('tool_call_id') == 'board-call'
                  and MARKER in str(last['content']) and '[~]' in str(last['content']))
            return {'content': 'model-board-verified' if ok else 'wrong-tool-result'}, 'stop'
        names = [item['function']['name'] for item in payload.get('tools', [])]
        if names.count('todo') != 1:
            return {'content': 'missing-or-duplicate-checklist'}, 'stop'
        return {'tool_calls': [{'index': 0, 'id':'board-call', 'type':'function',
                               'function': {'name': 'todo', 'arguments': json.dumps(BOARD)}}]}, 'tool_calls'


def run(binary, backend, terminal):
    with TemporaryDirectory(prefix='norte-task-planning-') as tmp, ExitStack() as stack:
        root = Path(tmp)
        replay = ChecklistReplay()
        stack.callback(replay.server_close)
        stack.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), root, backend, replay, 'fixture.txt', 'unused')
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        path = rt.config / 'service.json'
        cfg = json.loads(path.read_text())
        agent = cfg['agents'][0]
        agent['approvals']['allow'].append('todo')
        agent['plugins'] = {PLUGIN: {'capabilities':['read_history','read_state','write_state','run_session_tool']}}
        cfg['plugin_composition'] = {'bundled':[PLUGIN], 'strategies':{'tool.todo':PLUGIN}}
        cfg['agents'].append(dict(agent,id='task-no-grants',plugins={}))
        save(path,cfg)
        stack.callback(rt.stop)
        rt.start()
        def new():
            return rt.api('sessions', {'agent_id':'norte-code', 'title':'Checklist fixture'})['session_id']
        def show(sid):
            return rt.cli('service', 'plugins', '--live', 'run', '--session',sid,'task-show')
        sid = new()
        actual = rt.cli('--session-id',sid,'--timeout','12','-p',PROMPT)
        assert actual == 'model-board-verified', actual
        assert len(replay.calls) == 2, 'model did not execute exactly one tool'
        # A legacy built-in returning identical output cannot satisfy this namespaced revision.
        expected = 'revision 1\n0/1 done\n[~] '+MARKER
        assert show(sid) == expected, 'model call did not commit the extension state'
        assert show(new()) == 'revision 0\n(the task list is empty)', 'session scope lost'
        rt.stop()
        rt.start()
        if backend != 'memory':
            assert show(sid) == expected, 'provider-visible checklist and durable state diverged'
            if terminal:
                interface = rt.config / 'cli.json'
                save(interface,dict(json.loads(interface.read_text()), interactive_tool_review=True))
                screen = CheckedScreen(binary,rt,root)
                stack.callback(screen.stop)
                screen.draft()
                screen.run('send-keys','-t','probe','-l','/open '+sid)
                wait_for(lambda: ' · '+sid[:8] in screen.run('capture-pane','-p','-t','probe').decode(),
                         'target session suggestion')
                screen.run('send-keys','-t','probe','Enter')
                screen.expect('model-board-verified')
                screen.submit('/plugin run task-show')
                wait_for(lambda: all(label in screen.run('capture-pane','-p','-t','probe').decode()
                                     for label in ('Tasks','revision 1','[~] '+MARKER)),
                         'private extension view, revision and task body')
        else:
            assert show(new()) == 'revision 0\n(the task list is empty)'
        assert len(replay.calls) == 2, 'local actions or restart called the model'
        other = rt.api('sessions',{'agent_id':'task-no-grants','title':'No checklist grant'})['session_id']
        actual = rt.cli('-a','task-no-grants','--session-id',other,'--timeout','12','-p','Check the ungranted profile.')
        assert actual == 'no-task-tool', 'a missing extension grant silently reactivated the built-in todo'
        assert len(replay.calls) == 3, 'denial under a restricted profile caused an extra turn'


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',type=Path,required=True)
    parser.add_argument('--backend',choices=['memory','jsonl','sqlite'],required=True)
    parser.add_argument('--terminal',action='store_true')
    args = parser.parse_args()
    if args.terminal and args.backend == 'memory':
        parser.error('a retained checkout is required for the terminal restart check')
    binary = args.binary.resolve(strict=True)
    run(binary, args.backend, args.terminal)
    print(json.dumps({'status':'pass','backend':args.backend,'pty':args.terminal,
                      'binary_sha256':digest(binary),'driver_sha256':digest(Path(__file__))}))
