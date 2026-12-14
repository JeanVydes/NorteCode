#!/usr/bin/env python3
"""Norte CLI through a private service and one loopback provider. No live keys or calls."""
import argparse
import json
import secrets
import sqlite3
import threading
import time
import uuid
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from bookmark import SignedRuntime, save
from budgeted_summary import live_controller


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == '/v1/chat/completions'
        body = json.loads(self.rfile.read(int(self.headers['content-length'])))
        model = body['model']
        cap = body.get('max_completion_tokens', body.get('max_tokens'))
        self.server.requests.append((model, cap))
        if getattr(self.server, 'partial', False) and model == 'replayed':
            partial = dict(choices=[], usage=dict(prompt_tokens=40, completion_tokens=6, cost=0.125,
                                                  prompt_tokens_details=dict(cached_tokens=10)))
            data = ('data: '+json.dumps(partial)+'\n\n').encode()
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            release = getattr(self.server, 'release', None)
            if release is None:
                # A complete usage frame followed by a truncated HTTP body is a transport failure.
                self.send_header('Content-Length', str(len(data)+1))
            self.end_headers()
            self.wfile.write(data)
            if release is not None:
                # Only cancel after the client sees a delta downstream of Usage.
                self.wfile.write(b'data: {"choices":[{"index":0,"delta":{"content":"ready"}}]}\n\n')
                self.wfile.flush()
                release.wait(10)
            self.close_connection = True
            return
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
        if getattr(self.server, 'partial', False):
            usage = dict(prompt_tokens=80, completion_tokens=12, prompt_tokens_details=dict(cached_tokens=50))
            self.wfile.write(('data: '+json.dumps(dict(choices=[],usage=usage))+'\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


def check(binary, can_route, *, partial=False, narrow=True, backup_control=True):
    use_backup = can_route and backup_control
    assert not partial or use_backup, 'partial usage requires an authorized fallback'
    cap=500 if can_route and narrow else 1000
    with TemporaryDirectory(prefix='norte-inference-policy-') as folder, ExitStack() as stack:
        provider = ThreadingHTTPServer(('127.0.0.1',0),Provider)
        provider.requests = []
        provider.partial = partial
        threading.Thread(target=provider.serve_forever,daemon=True).start()
        stack.callback(provider.server_close)
        stack.callback(provider.shutdown)
        rt = SignedRuntime(str(binary),Path(folder),'sqlite' if partial else 'memory',provider,'unused.txt','fixture')
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        models = rt.config/'models.json'
        doc=json.loads(models.read_text())
        doc['models'][0]['supported_params'].append('max_output_tokens')
        backup=dict(doc['models'][0],id='backup',name='Backup',limit={'context':32000,'output':2000})
        if not backup_control:
            backup['supported_params']=['tools']
        doc['models'].append(backup)
        save(models,doc)
        service=rt.config/'service.json'
        cfg=json.loads(service.read_text())
        options=['evaluate_inference']+(['select_inference_route'] if can_route else [])
        cfg['plugin_composition']={'bundled':['inference-policy','conserve-output','lifecycle-observations'],
           'fallback_models':{'norte-code':{'fixture':['backup']}}}
        profile=cfg['agents'][0]
        profile['plugins']={'inference-policy':{'capabilities':options},
                            'conserve-output':{'capabilities':['apply_inference_layer'] if can_route and narrow else []},
                            'lifecycle-observations':{'capabilities':['observe_session','read_state','write_state']}}
        profile['retry']={'max_attempts':1,'backoff_ms':1,'max_delay_ms':10}
        save(service,cfg)
        stack.callback(rt.stop)
        rt.start()
        sid=rt.api('sessions',{'agent_id':'norte-code','title':'inference fixture'})['session_id']
        try:
            actual=rt.cli('--session-id',sid,'--timeout','9','-p','fixture-turn')
        except RuntimeError:
            if use_backup: raise
            actual=None
        if partial:
            db=Path(folder)/'store'/'norte-code'/'sessions.db'
            connection=sqlite3.connect(f'{db.as_uri()}?mode=ro',uri=True)
            stack.callback(connection.close)
            check_usage(connection,sid)
        seen=[name for name,_ in provider.requests]
        expected=['replayed','backup' if use_backup else 'replayed']
        if seen != expected or ((actual=='alternate-ok') != use_backup):
            raise AssertionError(f'expected {expected}, saw {seen}, accepted={actual=="alternate-ok"}')
        if can_route:
            assert [limit for _,limit in provider.requests] == [cap,cap], provider.requests
        if use_backup:
            summary=rt.cli('service','plugins','--live','run','--session',sid,'lifecycle-sample')
            assert 'Observed completions: 1;' in summary and 'fixture-turn' not in summary,summary
        print(json.dumps(dict(route_granted=can_route, observed_requests=provider.requests, completed=use_backup)),flush=True)
        if partial:
            check_interruption(rt, provider, connection, cap)


def check_usage(db, sid, *, interrupted=False):
    attempts = db.execute(
        'select model,status,input_tokens,output_tokens,cost_usd from requests where session=? order by started_at',
        (sid,)).fetchall()
    costs = db.execute(
        'select request_index,model,input_tokens,output_tokens,cache_read_tokens,cost_usd '
        'from costs where session=? order by request_index',(sid,)).fetchall()
    expected_attempts = [('replayed','cancelled' if interrupted else 'error',40,6,0.125)]
    expected_costs = [(1,'fixture/replayed',40,6,10,0.125)]
    expected = dict(requests=1,input_tokens=40,output_tokens=6,cache_read_tokens=10,
                    context_used=40,cost=0.125,unpriced=0)
    if not interrupted:
        expected_attempts.append(('backup','ok',80,12,None))
        expected_costs.append((2,'fixture/backup',80,12,50,None))
        expected.update(requests=2,input_tokens=120,output_tokens=18,cache_read_tokens=60,context_used=80,unpriced=1)
    assert attempts==expected_attempts,attempts
    assert costs==expected_costs,costs
    stats = json.loads(db.execute('select stats from logical_sessions where key=?',(sid,)).fetchone()[0])
    actual = {name:stats[name] for name in expected}
    assert actual==expected,actual
    print(json.dumps(dict(interrupted=interrupted, attempts=attempts, totals=actual)),flush=True)


def check_interruption(rt, provider, connection, cap):
    sid=rt.api('sessions',{'agent_id':'norte-code','title':'interrupted stream'})['session_id']
    turn=str(uuid.uuid4())
    provider.release=threading.Event()
    provider.requests.clear()
    try:
        with live_controller(rt,sid) as (client,stream):
            ack=rt.command(sid,'USER_INPUT',{'prompt':'probe','queue_policy':'reject'},client.client,turn)
            assert ack.get('accepted')
            cancelled=False
            deadline=time.monotonic()+12
            for line in stream:
                assert time.monotonic()<deadline, 'no terminal for interrupted turn'
                if not line.startswith(b'data:'):
                    continue
                event=json.loads(line[5:])
                if event.get('turn_id')!=turn:
                    continue
                payload=event['payload']
                if event['type']=='TOKEN_DELTA' and payload.get('delta')=='ready':
                    ack=rt.command(sid,'CANCEL_TURN',{},client.client,turn)
                    assert ack.get('accepted')
                    cancelled=True
                if event['type']=='TURN_STATE_CHANGED' and payload.get('state') in ('CANCELLED','COMPLETED','FAILED'):
                    assert cancelled and payload['state']=='CANCELLED',payload
                    break
            else:
                raise AssertionError('no terminal for interrupted turn')
    finally:
        provider.release.set()
    assert provider.requests==[('replayed',cap)],provider.requests
    check_usage(connection,sid,interrupted=True)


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
        # This independent model declares only its ceiling, not a request control.
        assert len(terminal)==1 and provider.requests==[('backup',None)],(terminal,provider.requests)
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
    # The wider fallback lacks the control needed to preserve the inherited cap.
    check(binary,True,backup_control=False)
    for narrow in (False,True):
        check(binary,True,partial=True,narrow=narrow)
    check_evaluation(binary,False)
    check_evaluation(binary,True)
    # The selected evaluator only receives a boolean check result. A valid JSON
    # shape is insufficient: changing just one cent must change the terminal.
    for granted, amount in [(False,1349),(True,1350),(True,1349)]:
        answer=json.dumps(dict(subtotal_cents=1250,tax_cents=100,total_cents=amount))
        check_evaluation(binary,granted,"require-balanced-receipt",answer,amount==1350)
