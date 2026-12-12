#!/usr/bin/env python3
"""Contrast idle/eager/fail-closed policy at real provider and public transcript boundaries."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory
from context_projection import (FIXTURE_TEXT, MARKER, SOURCE, UNIQUE, Witness, sequential_controller)
from bookmark import SignedRuntime, save, digest

STEP='BENCH_AUTO_BOUNDARY'
class UsageWitness(Witness):
    def __init__(self, reports):
        self.reports=reports
        super().__init__()
    def reported_usage(self,user,last):
        if not self.reports: return None
        count=30_000 if STEP in user else 500
        return {'prompt_tokens':count,'completion_tokens':32,'total_tokens':count+32}
    def select_reply(self,payload,user,last):
        if STEP in user:
            self.requests.append(payload['messages'])
            if last['role']=='tool':
                return {'content':'boundary-ok'},'stop'
            call={'index':0,'id':'second-grep','type':'function','function':{
                'name':'grep','arguments':json.dumps({'pattern':'nothing-matches-this','path':'fixture.txt'})}}
            return {'tool_calls':[call]},'tool_calls'
        return super().select_reply(payload,user,last)

def run(binary,backend,mode,reports):
    with TemporaryDirectory(prefix='norte-auto-context-') as tmp, ExitStack() as cleanup:
        replay=UsageWitness(reports)
        cleanup.callback(replay.server_close);cleanup.callback(replay.shutdown)
        rt=SignedRuntime(str(binary),Path(tmp),backend,replay,'fixture.txt',FIXTURE_TEXT)
        rt.env['NORTE_CODE_AUTH_TOKEN']=secrets.token_urlsafe(32)
        cfg_path=rt.config/'service.json';cfg=json.loads(cfg_path.read_text())
        cfg['plugin_composition']={'bundled':['context-compaction'],'strategies':{'context.automatic':'context-compaction'}}
        agent=cfg['agents'][0]
        agent['approvals']['allow'].append('grep')
        # No manual activation, scoped mutation, raw inference, or arbitrary tools granted.
        agent['plugins']={'context-compaction':{'capabilities':['read_history','read_context','transform_context']}}
        agent['compaction']={'enabled':True,'threshold':0.75,'trigger':mode,'keep_recent':1}
        save(cfg_path,cfg);cleanup.callback(rt.stop);rt.start()
        sid=rt.api('sessions',{'agent_id':'norte-code','title':'automatic context fixture'})['session_id']
        def turn(prompt):return rt.cli('--session-id',sid,'--timeout','12','-p',prompt)
        def canonical():
            with sequential_controller(rt,sid) as controller:
                result=rt.command(sid,'HISTORY_GET',{'limit':64,'include_rewound':False},controller.client)
            items=next(f['payload']['items'] for f in result['events'] if f['type']=='HISTORY_PAGE')
            hits=[row for row in items if UNIQUE in json.dumps(row)]
            assert len(hits)==1 and hits[0].get('id')
            return hits[0]
        assert turn('BENCH_CONTEXT_GREP')==SOURCE
        # The public window does not invent IDs for an unsettled turn. Supply a
        # second, genuinely settled turn so the first tool result is older than
        # the configured protected tail even while the next tool round is live.
        assert turn('BENCH_SOURCE_SPACER')=='bench-ok'
        original=canonical()
        assert turn(STEP)=='boundary-ok'
        assert turn('BENCH_AUTO_PLAIN')=='bench-ok'
        # No summary calls, tool dispatch rewrites, or hidden retries.
        assert len(replay.requests)==6, len(replay.requests)
        before,inside,after=(next(m for m in req if m['role']=='tool') for req in replay.requests[3:])
        def masked(row):
            assert row['tool_call_id']==before['tool_call_id']
            text=json.dumps(row)
            assert (UNIQUE in text)!=(MARKER in text),text[:200]
            return MARKER in text
        actual=[masked(row) for row in (before,inside,after)]
        # Last wire request has a new user and no extra tool call.
        expected=[False,mode=='eager' and reports,reports]
        assert actual==expected,(actual,expected)
        assert canonical()==original
        return {'mode':mode,'backend':backend,'usage_reported':reports,'provider_calls':6,
            'mask_before_inside_next':actual,'canonical_id_unchanged':True,'sha256':digest(binary)}

if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--binary',required=True,type=Path)
    parser.add_argument('--backend',choices=('sqlite','memory','jsonl'),default='sqlite')
    parser.add_argument('--mode',choices=('idle','eager'),required=True)
    parser.add_argument('--omit-usage',action='store_true')
    args=parser.parse_args()
    print(json.dumps(run(args.binary.resolve(strict=True),args.backend,args.mode,not args.omit_usage)))
