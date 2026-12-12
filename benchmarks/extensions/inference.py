#!/usr/bin/env python3
"""Norte CLI through a private service and one loopback provider. No live keys or calls."""
import argparse
import json
import secrets
import sqlite3
import threading
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from bookmark import SignedRuntime, save


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == '/v1/chat/completions'
        body = json.loads(self.rfile.read(int(self.headers['content-length'])))
        model = body['model']
        cap = body.get('max_completion_tokens', body.get('max_tokens'))
        self.server.requests.append((model, cap))
        if model == 'replayed':
            msg = b'{"error":{"message":"transient model overload","type":"server_error"}}'
            self.send_response(503)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(msg)))
            self.end_headers()
            self.wfile.write(msg)
            return
        assert model == 'backup'
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream')
        self.end_headers()
        for delta, reason in [({'role':'assistant'},None),({'content':getattr(self.server,'answer','alternate-ok')},None),({},'stop')]:
            event = dict(id='test',object='chat.completion.chunk',created=1,model=model,
                         choices=[dict(index=0,delta=delta,finish_reason=reason)])
            self.wfile.write(('data: '+json.dumps(event)+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def check(binary, can_route):
    with TemporaryDirectory(prefix='norte-inference-policy-') as folder, ExitStack() as stack:
        provider = ThreadingHTTPServer(('127.0.0.1',0),Provider)
        provider.requests = []
        threading.Thread(target=provider.serve_forever,daemon=True).start()
        stack.callback(provider.server_close)
        stack.callback(provider.shutdown)
        rt = SignedRuntime(str(binary),Path(folder),'memory',provider,'unused.txt','fixture')
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        models = rt.config/'models.json'
        doc=json.loads(models.read_text())
        doc['models'].append(dict(doc['models'][0],id='backup',name='Backup',limit={'context':32000,'output':2000}))
        save(models,doc)
        service=rt.config/'service.json'
        cfg=json.loads(service.read_text())
        options=['evaluate_inference']+(['select_inference_route'] if can_route else [])
        cfg['plugin_composition']={'bundled':['inference-policy','conserve-output','lifecycle-observations'],
           'fallback_models':{'norte-code':{'fixture':['backup']}}}
        profile=cfg['agents'][0]
        profile['plugins']={'inference-policy':{'capabilities':options},
                            'conserve-output':{'capabilities':['apply_inference_layer'] if can_route else []},
                            'lifecycle-observations':{'capabilities':['observe_session','read_state','write_state']}}
        profile['retry']={'max_attempts':1,'backoff_ms':1,'max_delay_ms':10}
        save(service,cfg)
        stack.callback(rt.stop)
        rt.start()
        sid=rt.api('sessions',{'agent_id':'norte-code','title':'inference fixture'})['session_id']
        try:
            actual=rt.cli('--session-id',sid,'--timeout','9','-p','fixture-turn')
        except RuntimeError:
            if can_route: raise
            actual=None
        seen=[name for name,_ in provider.requests]
        expected=['replayed','backup' if can_route else 'replayed']
        if seen != expected or ((actual=='alternate-ok') != can_route):
            raise AssertionError(f'expected {expected}, saw {seen}, accepted={actual=="alternate-ok"}')
        if can_route:
            assert [cap for _,cap in provider.requests] == [500,500], provider.requests
            summary=rt.cli('service','plugins','--live','run','--session',sid,'lifecycle-sample')
            assert 'Observed completions: 1;' in summary and 'fixture-turn' not in summary,summary
        print(json.dumps(dict(route_granted=can_route, observed_requests=provider.requests, completed=can_route)),flush=True)


def check_evaluation(binary, enabled, policy="require-public-text", answer="", valid=False):
    with TemporaryDirectory(prefix='norte-evaluation-') as folder, ExitStack() as stack:
        root=Path(folder)
        provider=ThreadingHTTPServer(('127.0.0.1',0),Provider)
        provider.requests=[]
        provider.answer=answer
        threading.Thread(target=provider.serve_forever,daemon=True).start()
        stack.callback(provider.server_close)
        stack.callback(provider.shutdown)
        rt=SignedRuntime(str(binary),root,'sqlite',provider,'unused.txt','fixture')
        rt.env['NORTE_CODE_AUTH_TOKEN']=secrets.token_urlsafe(32)
        service=rt.config/'service.json'
        cfg=json.loads(service.read_text())
        cfg['plugin_composition']={'bundled':[policy]}
        cfg['agents'][0].update(default_model='backup',plugins={policy:{'capabilities':['evaluate_inference'] if enabled else []}})
        save(service,cfg)
        models=rt.config/'models.json'
        doc=json.loads(models.read_text())
        doc['models'][0]['id']='backup'
        save(models,doc)
        stack.callback(rt.stop)
        rt.start()
        sid=rt.api('sessions',{'agent_id':'norte-code','title':'completion fixture'})['session_id']
        try:
            rt.cli('--session-id',sid,'--timeout','9','-p','verify this fixture')
        except RuntimeError:
            pass  # The durable terminal, not formatted CLI output, decides this assertion.
        db=root/'store'/'norte-code'/'sessions.db'
        connection=sqlite3.connect(f'{db.as_uri()}?mode=ro',uri=True)
        stack.callback(connection.close)
        rows=[json.loads(raw) for raw, in connection.execute('select frame from replay_frames where session_id=? order by seq',(sid,))]
        terminal=[frame for frame in rows if frame['type']=='TURN_STATE_CHANGED' and frame['payload']['state'] in ('FAILED','CANCELLED','COMPLETED')]
        assert len(terminal)==1 and len(provider.requests)==1,(terminal,provider.requests)
        expected='CANCELLED' if enabled and not valid else 'COMPLETED'
        assert terminal[0]['payload']['state']==expected,terminal
        if expected=='CANCELLED':
            assert 'inference policy rejected completion' in json.dumps(terminal[0].get('ext')),terminal
        print(json.dumps(dict(policy=policy, evaluation_granted=enabled, provider_requests=len(provider.requests),terminal=expected)),flush=True)


if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--binary',type=Path,required=True)
    binary=parser.parse_args().binary.resolve()
    check(binary,False)
    check(binary,True)
    check_evaluation(binary,False)
    check_evaluation(binary,True)
    # The selected evaluator only receives a boolean check result. A valid JSON
    # shape is insufficient: changing just one cent must change the terminal.
    for granted, amount in [(False,1349),(True,1350),(True,1349)]:
        answer=json.dumps(dict(subtotal_cents=1250,tax_cents=100,total_cents=amount))
        check_evaluation(binary,granted,"require-balanced-receipt",answer,amount==1350)
