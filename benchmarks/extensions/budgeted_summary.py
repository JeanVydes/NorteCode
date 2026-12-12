#!/usr/bin/env python3
"""Two-step budgeted summary over real authenticated RAEP and synthetic Anthropic HTTP."""
import argparse
from contextlib import ExitStack, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory
import threading
import time
import urllib.error
import urllib.request
import uuid
from bookmark import HTTP, Session, SignedRuntime, digest, save
from context_projection import sequential_controller

SOURCE='BUDGET_SOURCE_b78ea5'
SUMMARY='fixture result: green'
CALL='toolu_fixture_source'
RECIPE='Summarize the following tool output as factual context.'
CAPS=['read_history','read_context','prepare_context','activate_context','request_budgeted_summary']

class Wire(BaseHTTPRequestHandler):
    def log_message(self,*_): pass
    def do_POST(self):
        req=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.server.requests.append((self.path,req))
        if self.path=='/v1/messages/count_tokens':
            data=b'{"input_tokens":11}'
            self.send_response(200); self.send_header('content-type','application/json')
            self.send_header('content-length',str(len(data)));self.end_headers();self.wfile.write(data)
            return
        if self.path!='/v1/messages':
            self.send_error(404)
            return
        msgs=req['messages']
        summ=len(msgs)==1 and RECIPE in json.dumps(msgs)
        last=json.dumps(msgs[-1]['content'])
        tool=not summ and 'MAKE_SOURCE' in last and 'tool_result' not in last
        block=({'type':'tool_use','id':CALL,'name':'grep','input':{}} if tool else {'type':'text','text':''})
        delta=({'type':'input_json_delta','partial_json':json.dumps({'path':'fixture.txt','pattern':'BUDGET_SOURCE_'})}
               if tool else {'type':'text_delta','text':SUMMARY if summ else 'fixture-ok'})
        events=[
            {'type':'message_start','message':{'id':'msg_fixture','type':'message','role':'assistant',
             'model':'replayed','content':[],'stop_reason':None,'stop_sequence':None,'usage':{'input_tokens':11,'output_tokens':0}}},
            {'type':'content_block_start','index':0,'content_block':block},
            {'type':'content_block_delta','index':0,'delta':delta},{'type':'content_block_stop','index':0},
            {'type':'message_delta','delta':{'stop_reason':'tool_use' if tool else 'end_turn','stop_sequence':None},
             'usage':{'output_tokens':4}},{'type':'message_stop'}]
        data=''.join('event: '+e['type']+'\ndata: '+json.dumps(e)+'\n\n' for e in events).encode()
        self.send_response(200); self.send_header('content-type','text/event-stream')
        self.send_header('content-length',str(len(data))); self.end_headers(); self.wfile.write(data)

def private(rt,c,confirm,body,expected):
    url=rt.base+'/raep/v1/sessions/'+c.sid+'/summary-review'+('/confirm' if confirm else '')
    headers={**rt.headers(),'content-type':'application/json','x-norte-client-id':c.client,
             'x-norte-approval-controller':c.proof}
    req=urllib.request.Request(url,data=json.dumps(body).encode(),headers=headers)
    try: response=HTTP.open(req,timeout=8)
    except urllib.error.HTTPError as error: response=error
    with response:
        assert response.status==expected,(confirm,expected,response.status)
        assert response.headers.get('cache-control')=='no-store'
        return json.load(response) if expected in (200,202) else None

def history(rt,c):
    result=rt.command(c.sid,'HISTORY_GET',{'limit':64,'include_rewound':False},c.client)
    page,=[f['payload'] for f in result['events'] if f['type']=='HISTORY_PAGE']
    assert not page.get('has_more')
    return page['items']

def source_block(payload):
    block,=[b for m in payload['messages'] if isinstance(m['content'],list)
            for b in m['content'] if b['type']=='tool_result' and b['tool_use_id']==CALL]
    return block

@contextmanager
def live_controller(rt,sid):
    # The shared sequential_controller exposes the proof for actions but does not
    # expose the SSE body. This equivalent attachment keeps the body for the turn.
    client=str(uuid.uuid4())
    url=(rt.base+'/raep/v1/sessions/'+sid+'/events?mode=controller&takeover=false'
         +'&agent_id=norte-code&client_id='+client)
    request=urllib.request.Request(url,headers={**rt.headers(),'accept':'text/event-stream',
        'x-norte-client-id':client,'x-norte-approval-review':'interactive'})
    deadline=time.monotonic()+5
    while True:
        try: stream=HTTP.open(request,timeout=12)
        except urllib.error.HTTPError as error:
            code=error.code;error.close()
            if code!=409 or time.monotonic()>=deadline: raise
            time.sleep(.05)
        else: break
    with stream:
        proof=stream.headers['x-norte-approval-controller']
        assert proof
        yield Session(rt,sid,client,proof),stream


def in_controller_turn(rt,c,stream,text):
    turn=str(uuid.uuid4())
    reply=rt.command(c.sid,'USER_INPUT',{'prompt':text,'queue_policy':'reject'},c.client,turn)
    assert reply.get('accepted'), 'turn rejected'
    pieces=[]
    deadline=time.monotonic()+12
    for line in stream:
        assert time.monotonic()<deadline,'no terminal on admitting controller'
        if not line.startswith(b'data:'): continue
        event=json.loads(line[5:])
        payload=event['payload']
        assert payload.get('code')!='REPLAY_TRUNCATED','controller lagged'
        if event.get('turn_id')!=turn: continue
        assert event['session_id']==c.sid
        if event['type']=='TOKEN_DELTA' and payload.get('channel','').lower()=='text':
            pieces.append(payload['delta'])
        if event['type']=='TURN_STATE_CHANGED' and payload['state'] in ('COMPLETED','FAILED','STOPPED','CANCELLED'):
            assert payload['state']=='COMPLETED' and ''.join(pieces)=='fixture-ok'
            return
    raise AssertionError('controller stream ended before terminal')


def run(binary):
    with TemporaryDirectory(prefix='norte-budget-review-') as d, ExitStack() as cleanup:
        server=ThreadingHTTPServer(('127.0.0.1',0),Wire);server.requests=[]
        cleanup.callback(server.server_close);cleanup.callback(server.shutdown)
        threading.Thread(target=server.serve_forever,daemon=True).start()
        origin=f'http://127.0.0.1:{server.server_port}'
        rt=SignedRuntime(str(binary),Path(d),'sqlite',server,'fixture.txt',(SOURCE+' benign receipt\n')*12)
        cleanup.callback(rt.stop);rt.sample_action=lambda *_:None
        rt.env['NORTE_CODE_AUTH_TOKEN']=secrets.token_urlsafe(32)
        pp=rt.config/'providers.json';providers=json.loads(pp.read_text())
        providers['providers']['fixture']['wires'][0]['schema']='anthropic';save(pp,providers)
        mp=rt.config/'models.json'; models=json.loads(mp.read_text())
        models['models'][0]['supported_params'].append('max_tokens')
        save(mp,models)
        path=rt.config/'service.json';cfg=json.loads(path.read_text())
        cfg['plugin_composition']={'bundled':['context-compaction']}
        cfg['agents'][0]['approvals']['allow'].append('grep')
        cfg['agents'][0]['plugins']={'context-compaction':{'capabilities':CAPS}}
        save(path,cfg);rt.start()
        sid=rt.api('sessions',{'agent_id':'norte-code','title':'summary budget witness'})['session_id']
        def turn(text):
            assert rt.cli('--session-id',sid,'--timeout','12','-p',text)=='fixture-ok'
        turn('MAKE_SOURCE');turn('SOURCE_SETTLED')
        baseline=len(server.requests)
        assert baseline==3 and SOURCE in json.dumps(source_block(server.requests[-1][1]))
        with sequential_controller(rt,sid) as old:
            before=history(rt,old)
            row,=[r for r in before if SOURCE in json.dumps(r)]
            item=row['id'];assert item
            offer={'action':'context-prepare','source_item_id':item,'max_total_tokens':32,'max_output_tokens':8}
            private(rt,old,False,dict(offer,source_item_id='missing-fixture-row'),403)
            old_review=private(rt,old,False,offer,200)
            assert len(server.requests)==baseline
        with live_controller(rt,sid) as (c,stream):
            private(rt,c,True,{'challenge':old_review['challenge']},403)
            private(rt,old,True,{'challenge':old_review['challenge']},403)
            review=private(rt,c,False,offer,200)
            assert review['challenge']!=old_review['challenge']
            for k,v in dict(owner='context-compaction',provider='fixture',model='replayed',origin=origin,
                            source_item_id=item,max_remote_counts=1,max_generations=1,
                            max_total_tokens=32,max_output_tokens=8).items():
                assert review[k]==v,(k,review[k],v)
            assert review['expires_in_ms']>0 and SOURCE not in json.dumps(review)
            private(rt,c,True,{'challenge':str(uuid.uuid4())},403)
            assert history(rt,c)==before and len(server.requests)==baseline
            choice={'challenge':review['challenge']}
            receipt=private(rt,c,True,choice,202);ticket=receipt['ticket'];assert ticket
            private(rt,c,True,choice,403)
            deadline=time.monotonic()+8
            while len(server.requests)<baseline+2 and time.monotonic()<deadline: time.sleep(.02)
            pair=server.requests[baseline:]
            assert [p for p,_ in pair]==['/v1/messages/count_tokens','/v1/messages'],[p for p,_ in pair]
            counted,generated=(body for _,body in pair)
            assert counted['messages']==generated['messages'] and len(counted['messages'])==1
            assert counted['model']==generated['model']=='replayed'
            encoded=json.dumps(generated['messages'])
            assert RECIPE in encoded and SOURCE in encoded and 'MAKE_SOURCE' not in encoded
            assert generated['max_tokens']==8 and generated['stream'] is True and not generated.get('tools')
            assert history(rt,c)==before
            while True:
                outcome=c.action(ticket,name='context-apply')
                if outcome!='Checkpoint preparation is still pending.': break
                assert time.monotonic()<deadline,'summary worker never produced a prepared ticket'
                time.sleep(.02)
            assert outcome=='Activated prepared context revision 1.',outcome
            assert history(rt,c)==before
            in_controller_turn(rt,c,stream,'CHECK_APPLIED')
            assert len(server.requests)==baseline+3
            effective=source_block(server.requests[-1][1])
            assert SUMMARY in json.dumps(effective) and SOURCE not in json.dumps(effective)
            assert row in history(rt,c)
        # The old grant was lease-bound; do not use a new CLI controller to
        # assert the positive above. This next controller checks the opposite.
        with live_controller(rt,sid) as (fresh,fresh_stream):
            private(rt,c,True,choice,403)
            in_controller_turn(rt,fresh,fresh_stream,'CHECK_AFTER_CONTROLLER_CLOSE')
            assert len(server.requests)==baseline+4
            raw=source_block(server.requests[-1][1])
            assert SOURCE in json.dumps(raw) and SUMMARY not in json.dumps(raw)
            assert raw==source_block(server.requests[baseline-1][1])
            assert row in history(rt,fresh)
        print(json.dumps(dict(cli_sha256=digest(binary),driver_sha256=digest(Path(__file__)),
              backend='sqlite',wire='anthropic-loopback',source_id=item,source_tool_call_id=CALL,
              ordinary_requests=baseline+2,after_lease_close_source_restored=True,summary_counts=1,summary_generations=1,
              zero_summary_requests_before_confirm=True,replaced_lease_and_nonce_replay_denied=True,
              explicit_apply=True,canonical_row_unchanged=True)))

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('--binary',required=True,type=Path)
    run(parser.parse_args().binary.resolve(strict=True))
