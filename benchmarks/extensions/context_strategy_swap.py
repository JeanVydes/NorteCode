#!/usr/bin/env python3
"""Two different owners of context.automatic; loopback only, one durable session, explicit restarts."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import re
import secrets
import shutil
from tempfile import TemporaryDirectory

from bookmark import Replay, SignedRuntime, digest, save
from context_projection import MARKER, sequential_controller

OFFICIAL = 'context-compaction'
ALTERNATE = 'count-observations'
GRANTS = ['read_history', 'read_context', 'transform_context']
COUNT = re.compile(r'\[counted observations: [1-9][0-9]*\]')


class Capture(Replay):
    def __init__(self):
        self.messages = []
        self.legacy_summary_requests = []
        super().__init__()

    def reported_usage(self, user, _last):
        tokens = 30_000 if 'PRESSURE' in user else 500
        return {'prompt_tokens': tokens, 'completion_tokens': 20, 'total_tokens': tokens + 20}

    def select_reply(self, payload, user, last):
        self.messages.append(payload['messages'])
        # Distinguish hidden fallback compaction requests from ordinary tool continuations.
        if 'Write a concise handoff for the assistant' in user:
            self.legacy_summary_requests.append(len(self.messages))
            print(json.dumps({'unexpected_legacy_summary_request': True,
                              'request_number': len(self.messages),
                              'last_role': last['role']}), flush=True)
            return {'content': 'legacy-summary-fixture-reply'}, 'stop'
        phase = int(re.search(r'SWAP_(\d+)', user).group(1))
        source, pressure = 'SOURCE' in user, 'PRESSURE' in user
        if (source or pressure) and last['role'] != 'tool':
            tag = 'source' if source else 'pressure'
            function = {'name':'grep', 'arguments':json.dumps({
                'path':'fixture.txt', 'pattern':'observation-' if source else 'no-matches-expected'})}
            return {'tool_calls':[{'type':'function','index':0,'id':f'{tag}-{phase}','function':function}]}, 'tool_calls'
        return {'content':'swap-ok'}, 'stop'


def tool_row(messages, key):
    row, = [msg for msg in messages if msg['role'] == 'tool' and msg.get('tool_call_id') == key]
    return json.dumps(row['content'], ensure_ascii=False)


def history(rt, sid):
    with sequential_controller(rt, sid) as client:
        reply = rt.command(sid, 'HISTORY_GET', {'limit': 100,'include_rewound':False}, client.client)
    page, = [frame['payload'] for frame in reply['events'] if frame['type'] == 'HISTORY_PAGE']
    assert not page.get('has_more'), 'fixture no longer fits in one bounded page'
    return page['items']


def run(binary, library, compose_guidance=False):
    from prompt_guidance import GUIDANCE
    from turn_guidance import INITIAL, LATER, TOOL
    guidance_markers = (GUIDANCE, INITIAL, LATER, TOOL)
    host_prefix = None
    sha = digest(binary), digest(library), digest(Path(__file__))
    with TemporaryDirectory(prefix='norte-strategy-swap-') as temp, ExitStack() as stack:
        root = Path(temp)
        wire = Capture()
        stack.callback(wire.server_close)
        stack.callback(wire.shutdown)
        rt = SignedRuntime(str(binary), root, 'sqlite', wire, 'fixture.txt', '')
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        plugins = root / 'plugins'
        plugins.mkdir()
        dest = plugins / (ALTERNATE + library.suffix)
        shutil.copyfile(library, dest)
        rt.env['NORTE_CODE_PLUGINS'] = str(plugins)
        stack.callback(rt.stop)
        path = rt.config / 'service.json'
        cfg = json.loads(path.read_text())
        agent = cfg['agents'][0]
        agent['approvals']['allow'].append('grep')
        agent['compaction'] = {'enabled':True,'threshold':0.75,'trigger':'eager'}
        sid, last_history, originals = None, [], []
        # The independent owner ignores keep_recent. The host must still protect the tail.
        # Across restarts, remove only read_context while retaining transformation
        # and independent turn guidance. Restore it before changing retention.
        phases = [(OFFICIAL,None,'official',1),(ALTERNATE,None,'alternate',1),
                  (ALTERNATE,'read_context','original',1),(ALTERNATE,None,'alternate',1),
                  (ALTERNATE,None,'original',64),(ALTERNATE,'transform_context','original',1),
                  (OFFICIAL,None,'official',1)]
        for n,(owner,withheld,expected,keep_recent) in enumerate(phases,1):
            capabilities = [cap for cap in GRANTS if cap != withheld]
            grant = 'transform_context' in capabilities
            agent['compaction']['keep_recent'] = keep_recent
            cfg['plugin_composition'] = {'bundled':[OFFICIAL], 'strategies':{'context.automatic':owner}}
            agent['plugins'] = {OFFICIAL:{'capabilities':GRANTS},
                                ALTERNATE:{'capabilities':capabilities}}
            want = None
            if compose_guidance:
                # Explicit selections, not a claim about every default in the stock bundle.
                want = 'prompt-guidance' if owner == OFFICIAL else 'turn-guidance'
                cfg['plugin_composition']['bundled'].append(want)
                rights = ['contribute_prompt' if owner == OFFICIAL else 'compose_turn_prompt']
                agent['plugins'][want] = {'capabilities': rights if grant else []}
            save(path,cfg)
            assert digest(dest) == sha[1]
            rt.start()
            if sid is None:
                sid = rt.api('sessions', {'agent_id':'norte-code','title':'strategy interchange'})['session_id']
            else:
                assert history(rt,sid) == last_history, 'canonical rows changed across a policy restart'
            if n == 2:
                with sequential_controller(rt, sid) as client:
                    reply = rt.command(sid, 'CONTEXT_PIN', {'turn_ids':[originals[0]['turn_id']]}, client.client)
                assert any(e['type']=='CONTEXT_UPDATED' and e['payload']['pinned_turn_ids']==[originals[0]['turn_id']]
                           for e in reply['events'])
            marker = f'SWAP_PAYLOAD_{n}_only'
            (rt.workspace / 'fixture.txt').write_text('\n'.join(f'{marker} observation-{i:02} '+('x'*48)
                                                               for i in range(20))+'\n')
            start = len(wire.messages)
            for stage in ('SOURCE','SPACER','PRESSURE','FINAL'):
                result = rt.cli('--session-id',sid,'--timeout','15','-p',f'SWAP_{n} {stage}')
                assert not wire.legacy_summary_requests, ('selected strategy fell back to native summary', wire.legacy_summary_requests)
                if result != 'swap-ok':
                    rows = wire.messages[start:]
                    calls = [{'roles':[m['role'] for m in req],
                              'tool_ids':[m.get('tool_call_id') for m in req if m['role']=='tool'],
                              'official_marker':any(MARKER in json.dumps(m['content']) for m in req if m['role']=='tool'),
                              'alternate_marker':any(COUNT.search(json.dumps(m['content'])) for m in req if m['role']=='tool')}
                             for req in rows]
                    # Synthetic local traffic only; record metadata, never daemon configuration.
                    state = rt.api('sessions')
                    session = next(r for r in state['sessions'] if r['session_id']==sid)
                    raise AssertionError(dict(phase=n,stage=stage,cli_output=result,provider_calls=calls,
                                              session_status=session.get('status')))
            requests = wire.messages[start:]
            assert len(requests) == 6, ('extra calls, missing tool or retry',len(requests))
            if compose_guidance:
                for req in requests:
                    privileged = [r for r in req if r['role'] in ('system','developer')]
                    if host_prefix is None: host_prefix = privileged
                    assert privileged and privileged == host_prefix, 'privileged prefix changed'
                    seen = {m for m in guidance_markers if any(m in json.dumps(r) for r in req)}
                    assert all(r['role']=='user' for r in req if any(m in json.dumps(r) for m in guidance_markers))
                    expected_marks = {GUIDANCE} if owner==OFFICIAL else ({INITIAL,LATER,TOOL} if grant else set())
                    assert seen == expected_marks, (n,seen,expected_marks)
            key = f'source-{n}'
            original_wire = tool_row(requests[1],key)
            assert marker in original_wire and MARKER not in original_wire and not COUNT.search(original_wire)
            for outgoing in requests[-2:]:
                text = tool_row(outgoing,key)
                flags = (MARKER in text, bool(COUNT.search(text)), marker in text)
                assert flags == (expected=='official',expected=='alternate',expected=='original'), (n,flags,expected)
                if expected=='original':
                    assert text == original_wire, 'protected source bytes were transformed'
                if n >= 2:
                    assert tool_row(outgoing,'source-1') == first_wire, 'pinned result changed'
            if n == 1:
                first_wire = original_wire
            last_history = history(rt,sid)
            canonical = json.dumps(last_history, ensure_ascii=False)
            assert MARKER not in canonical and not COUNT.search(canonical), 'projection entered canonical history'
            if compose_guidance:
                assert all(mark not in json.dumps(last_history) for mark in guidance_markers), 'guidance leaked to canonical history'
            hits = [item for item in last_history if marker in json.dumps(item)]
            assert len(hits)==1 and hits[0].get('id'), 'expected one canonical source item'
            originals.extend(hits)
            by_id = {item['id']:item for item in last_history if item.get('id')}
            assert all(by_id.get(item['id'])==item for item in originals), 'source item or ID was rewritten'
            print(json.dumps({'phase':n,'selected':owner,'alternative_transform_granted':grant,
                              'withheld_context_capability':withheld,
                              'observed':expected,'keep_recent':keep_recent,'requests':len(requests),'native_summary_calls':len(wire.legacy_summary_requests),
                              'unchanged_sources':len(originals),
                              **({'prompt_owner':want,'prompt_granted':grant,'stable_host_prefix':True} if compose_guidance else {}),
                              'cli_sha256':sha[0],'native_sha256':sha[1],'driver_sha256':sha[2]}),flush=True)
            rt.stop()
        assert sha == (digest(binary),digest(library),digest(Path(__file__)))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',required=True,type=Path)
    parser.add_argument('--fixture',required=True,type=Path)
    parser.add_argument('--compose-guidance',action='store_true')
    args = parser.parse_args()
    run(args.binary.resolve(strict=True),args.fixture.resolve(strict=True),args.compose_guidance)
