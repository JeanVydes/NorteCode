"""Private TUI/RAEP consent using an isolated daemon, one synthetic tool result and loopback only."""
import argparse
from contextlib import ExitStack, closing
import io
import json
from pathlib import Path
import secrets
import sqlite3
import sys
from tempfile import TemporaryDirectory
import threading
import time
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT/'benchmarks/extensions'),str(ROOT/'benchmarks/replay-latency')]
from bookmark import HTTP
from autonomous import CheckedScreen, wait_for
from budgeted_summary import (CAPS, RECIPE, SOURCE, SignedRuntime, ThreadingHTTPServer, Wire,
                              digest, history, save, sequential_controller)

def run(daemon, tui):
    with TemporaryDirectory(prefix='norte-summary-tui-') as tmp, ExitStack() as cleanup:
        root=Path(tmp)
        server=ThreadingHTTPServer(('127.0.0.1',0),Wire);server.requests=[]
        cleanup.callback(server.server_close);cleanup.callback(server.shutdown)
        threading.Thread(target=server.serve_forever,daemon=True).start()
        origin=f'http://127.0.0.1:{server.server_port}'
        rt=SignedRuntime(str(daemon),root,'sqlite',server,'fixture.txt',(SOURCE+' benign receipt\n')*12)
        cleanup.callback(rt.stop);rt.sample_action=lambda *_:None
        rt.env['NORTE_CODE_AUTH_TOKEN']=secrets.token_urlsafe(32)
        p=rt.config/'providers.json';v=json.loads(p.read_text());v['providers']['fixture']['wires'][0]['schema']='anthropic';save(p,v)
        p=rt.config/'models.json';v=json.loads(p.read_text());v['models'][0]['supported_params'].append('max_tokens');save(p,v)
        p=rt.config/'service.json';v=json.loads(p.read_text());v['plugin_composition']={'bundled':['context-compaction']}
        v['agents'][0]['approvals']['allow'].append('grep');v['agents'][0]['plugins']={'context-compaction':{'capabilities':CAPS}}
        save(p,v);rt.start()
        p=rt.config/'cli.json';save(p,dict(json.loads(p.read_text()),interactive_tool_review=True))
        sid=rt.api('sessions',{'agent_id':'norte-code','title':'interactive quote proof'})['session_id']
        for text in ['MAKE_SOURCE','SOURCE_SETTLED']:
            assert rt.cli('--session-id',sid,'--timeout','12','-p',text)=='fixture-ok'
        with sequential_controller(rt,sid) as c:
            before=history(rt,c)
            row,=[r for r in before if SOURCE in json.dumps(r)]
            item=row['id']
        count=len(server.requests);assert count==3
        screen=CheckedScreen(tui,rt,root);cleanup.callback(screen.stop)
        screen.draft()
        screen.run('send-keys','-t','probe','-l','/open '+sid)
        screen.expect(' · '+sid[:8]);screen.run('send-keys','-t','probe','Enter')
        screen.expect('SOURCE_SETTLED')
        screen.submit(f'/plugin summary context-prepare {item} 32 8')
        screen.expect('PRIVATE SUMMARY REVIEW')
        for marker in [item,'context-compaction','fixture','replayed',origin,'Total token ceiling: 32','Output ceiling: 8']:
            screen.expect(marker)
        pane=screen.run('capture-pane','-p','-t','probe').decode()
        assert SOURCE not in pane and 'challenge' not in pane.lower()
        assert len(server.requests)==count
        screen.run('resize-window','-t','probe','-x','20','-y','6')
        screen.expect('PgDn: more')
        screen.run('send-keys','-t','probe','F8','F10','Enter')
        time.sleep(.15)
        assert len(server.requests)==count
        screen.run('resize-window','-t','probe','-x','110','-y','35')
        screen.expect('F8: review allow')
        screen.run('send-keys','-t','probe','F10','Enter')
        screen.run('send-keys','-t','probe','F8','F10','F10')
        time.sleep(.2)
        assert len(server.requests)==count
        screen.run('resize-window','-t','probe','-x','109','-y','34')
        screen.expect('F8: review allow')
        screen.run('send-keys','-t','probe','F8');screen.expect('F10: confirm')
        assert len(server.requests)==count
        screen.run('send-keys','-t','probe','F10')
        screen.expect('Candidate queued:')
        wait_for(lambda:len(server.requests)>=count+2,'summary pair')
        pair=server.requests[count:]
        assert [p for p,_ in pair]==['/v1/messages/count_tokens','/v1/messages']
        a,b=(r for _,r in pair)
        assert a['messages']==b['messages'] and b['max_tokens']==8 and RECIPE in json.dumps(b['messages'])
        assert SOURCE in json.dumps(b['messages'])
        screen.stop()
        # Reopen the actual SQLite store instead of depending on asynchronous SSE detach.
        rt.stop();rt.start()
        with sequential_controller(rt,sid) as c:
            assert history(rt,c)==before
            include=dict.fromkeys(('children','uploads','job_output','outputs','workspace'),False)
            exported=rt.command(sid,'SESSION_EXPORT',{'include':include},c.client)
            ready,=[f['payload'] for f in exported['events'] if f['type']=='SESSION_EXPORT_READY']
            req=urllib.request.Request(rt.base+'/raep/v1/exports/'+ready['export_id'],headers=rt.headers())
            with HTTP.open(req,timeout=5) as response, zipfile.ZipFile(io.BytesIO(response.read())) as bundle:
                exported_text=''.join(bundle.read(name).decode() for name in bundle.namelist())

        db=root/'store'/'norte-code'/'sessions.db'
        with closing(sqlite3.connect(f'{db.as_uri()}?mode=ro',uri=True)) as connection:
            frames=json.dumps([json.loads(raw) for raw, in connection.execute('select frame from replay_frames where session_id=?',(sid,))])
        private_markers=('"challenge"', '/plugin summary context-prepare', 'x-norte-approval-controller')
        for output in [frames,(root/'service.log').read_text(),exported_text]:
            assert not any(marker in output for marker in private_markers)
        print(json.dumps(dict(daemon=digest(daemon),tui=digest(tui),no_requests_before_gesture=True,
              remote_counts=1,remote_generations=1,canonical_history_unchanged=True,private_review_absent_from_export_journal_log=True)))

if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--daemon',type=Path,required=True);p.add_argument('--tui',type=Path,required=True)
    args=p.parse_args();run(args.daemon.resolve(),args.tui.resolve())
