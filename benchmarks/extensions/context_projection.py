#!/usr/bin/env python3
"""Real CLI, scoped extension, independent transcript read, and loopback wire witness."""
import argparse
from contextlib import ExitStack, contextmanager
import json
from pathlib import Path
import secrets
import shutil
import time
import urllib.error
from tempfile import TemporaryDirectory
from bookmark import Replay, SignedRuntime, controller, save, digest

MARKER = '[earlier tool output omitted]'
SOURCE = 'fixture-value-a1b2c3d4'
UNIQUE = 'PROJECTION_SOURCE_d8ac1702'
FIXTURE_TEXT = '\n'.join(f'{SOURCE} {UNIQUE} observation-{i:02} ' + 'x' * 40 for i in range(32)) + ' TAIL_NOT_IN_RETRIEVED_EXCERPT'

class Witness(Replay):
    def __init__(self):
        self.requests = []
        super().__init__()

    def select_reply(self, payload, user, last):
        # Captures only synthetic requests from the isolated loopback model.
        self.requests.append(payload['messages'])
        if 'BENCH_CONTEXT_GREP' in user and last['role'] != 'tool':
            call = {'index':0,'id':'context-grep','type':'function',
                    'function':{'name':'grep','arguments':json.dumps({'pattern':'observation-','path':'fixture.txt'})}}
            return {'tool_calls':[call]}, 'tool_calls'
        return super().select_reply(payload,user,last)

def tool_row(messages):
    rows = [msg for msg in messages if msg['role'] == 'tool']
    assert len(rows) == 1, 'expected one correlated result on the wire'
    return rows[0]

@contextmanager
def sequential_controller(rt, sid, *, agent='norte-code'):
    # SSE disconnect notification is asynchronous. We own every client in this
    # isolated HOME: retry only acquisition (never retry the command or takeover).
    deadline = time.monotonic() + 5
    with ExitStack() as stack:
        while True:
            try:
                session = stack.enter_context(controller(rt, sid, agent))
                break
            except urllib.error.HTTPError as error:
                code=error.code
                error.close()
                if code!=409 or time.monotonic()>=deadline:
                    raise
                time.sleep(0.05)
        yield session

def run(binary, library, backend, recall=False):
    with TemporaryDirectory(prefix='norte-projection-') as tmp, ExitStack() as cleanup:
        replay = Witness()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        root = Path(tmp)
        rt = SignedRuntime(str(binary), root, backend, replay, 'fixture.txt', FIXTURE_TEXT)
        rt.sample_action = lambda *_: None
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        plugins = root/'plugins'
        plugins.mkdir()
        if library:
            shutil.copyfile(library, plugins/('context-compaction'+library.suffix))
        rt.env['NORTE_CODE_PLUGINS'] = str(plugins)
        service = rt.config/'service.json'
        cfg = json.loads(service.read_text())
        if not library:
            cfg.setdefault('plugin_composition',{})['bundled']=['context-compaction']
        cfg['agents'][0]['approvals']['allow'].append('grep')
        cfg['agents'][0]['plugins'] = {'context-compaction': {'capabilities':['read_history','read_context','activate_context']}}
        if recall:
            if library:
                raise ValueError('recall comparison uses two bundled contributions')
            cfg['plugin_composition']['bundled'].append('context-recall')
            cfg['agents'][0]['plugins']['context-recall'] = dict(cfg['agents'][0]['plugins']['context-compaction'])
        save(service,cfg)
        cleanup.callback(rt.stop)
        rt.start()
        sid = rt.api('sessions', {'agent_id':'norte-code','title':'projection fixture'})['session_id']
        def turn(prompt):
            return rt.cli('--session-id',sid,'--timeout','12','-p',prompt)
        def observed_history():
            with sequential_controller(rt,sid) as session:
                reply = rt.command(sid,'HISTORY_GET',{'limit':64,'include_rewound':False},session.client)
            page = next(f['payload'] for f in reply['events'] if f['type']=='HISTORY_PAGE')
            hits = [row for row in page['items'] if UNIQUE in json.dumps(row)]
            assert len(hits)==1 and hits[0].get('id'), 'missing original canonical result'
            return hits[0]
        assert turn('BENCH_CONTEXT_GREP') == SOURCE
        assert turn('BENCH_PLAIN') == 'bench-ok'
        before = tool_row(replay.requests[-1])
        assert UNIQUE in json.dumps(before)
        original = observed_history()
        calls = len(replay.requests)
        with sequential_controller(rt,sid) as session:
            outcome = session.action('1024', name='context-activate')
        assert outcome == 'Activated request-only context revision 1.', outcome
        assert len(replay.requests)==calls
        assert turn('BENCH_AFTER_PROJECTION') == 'bench-ok'
        after = tool_row(replay.requests[-1])
        assert before['tool_call_id']==after['tool_call_id']
        assert MARKER in json.dumps(after) and UNIQUE not in json.dumps(replay.requests[-1])
        assert original == observed_history()
        if recall:
            calls = len(replay.requests)
            with sequential_controller(rt,sid) as session:
                miss = session.action('no-such-prior-value-19017', name='context-recall')
                assert miss.startswith('No matching eligible historical observation')
                chosen = session.action(UNIQUE, name='context-recall')
            assert chosen == 'Activated retrieved context revision 2.', chosen
            assert len(replay.requests)==calls
            assert turn('BENCH_RECALLED')=='bench-ok'
            selected=tool_row(replay.requests[-1])
            assert UNIQUE in json.dumps(selected) and 'TAIL_NOT_IN_RETRIEVED_EXCERPT' not in json.dumps(selected)
            assert len(json.dumps(selected)) < len(json.dumps(before))
            assert selected['tool_call_id']==before['tool_call_id'] and original==observed_history()
        if backend != 'memory':
            rt.stop()
            rt.start()
            assert turn('BENCH_AFTER_RESTART') == 'bench-ok'
            # A durable checkpoint survives, but this brand-new plugin generation
            # never inherits the authority previously used to apply it.
            assert UNIQUE in json.dumps(tool_row(replay.requests[-1]))
            assert original == observed_history()
            with sequential_controller(rt,sid) as session:
                renewed = session.action('3072' if recall else '2048', name='context-activate')
            assert renewed == f'Activated request-only context revision {3 if recall else 2}.', renewed
            assert turn('BENCH_REACTIVATED') == 'bench-ok'
            assert MARKER in json.dumps(tool_row(replay.requests[-1]))
            assert UNIQUE not in json.dumps(replay.requests[-1])
            assert original == observed_history()
        return {'case':'real_request_vs_canonical_history','backend':backend,'provider_calls':len(replay.requests),
                'scoped_recall':recall,'fixture_bytes':len(FIXTURE_TEXT),'canonical_id_unchanged':True,'renewed_after_restart':backend!='memory', 'binary_sha256':digest(binary),'distribution':'native' if library else 'bundled','library_sha256':digest(library) if library else None}

if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--binary',type=Path,required=True)
    parser.add_argument('--library',type=Path,help='Use an external trusted native package instead of the shipped distribution')
    parser.add_argument('--recall',action='store_true',help='Replace the mask from a second independent policy; requires bundled distribution')
    parser.add_argument('--backend',choices=['sqlite','jsonl','memory'],default='sqlite')
    args=parser.parse_args()
    print(json.dumps(run(args.binary.resolve(strict=True),args.library.resolve(strict=True) if args.library else None,args.backend,args.recall)))
