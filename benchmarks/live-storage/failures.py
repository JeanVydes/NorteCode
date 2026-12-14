"""Deterministic failures only; no live provider requests or credentials."""
import argparse, hashlib, json, socket, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'tools/benchmark-harness'))
from runtime import Runtime
from replay import Replay
from cases import run_case
from run import sample
class Handler(BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def do_POST(self):
        self.rfile.read(int(self.headers['Content-Length']))
        self.server.hits+=1
        if self.server.mode=='unavailable': self.send_error(503,'synthetic unavailable')
        elif self.server.mode=='disconnect': self.connection.shutdown(socket.SHUT_RDWR)
        else: self.server.release.wait(6);self.close_connection=True

def main(binary,out):
    out.mkdir(exist_ok=False,parents=True)
    with binary.open('rb') as f: sha=hashlib.file_digest(f,'sha256').hexdigest()
    for backend in ('memory','jsonl','sqlite'):
        for case in ('unavailable','disconnect','deadline','cancel_before_headers','cancel_turn'):
            fixture=Replay() if case.startswith('cancel') else ThreadingHTTPServer(('127.0.0.1',0),Handler)
            if not case.startswith('cancel'):
                fixture.mode=case;fixture.hits=0;fixture.release=threading.Event();threading.Thread(target=fixture.serve_forever,daemon=True).start()
            with tempfile.TemporaryDirectory() as tmp:
                rt=Runtime(binary,Path(tmp),backend,fixture,'fixture.txt','synthetic')
                row=dict(backend=backend,case=case,binary_sha256=sha)
                try:
                    rt.start();row["service_before"]=sample(rt.proc.pid);t=time.monotonic()
                    if case.startswith('cancel'):
                        row.update(run_case(case,(rt,fixture,{},'')));row['passed']=True
                    else:
                        p=subprocess.run([binary,'-p','Synthetic test','--timeout','2' if case=='deadline' else '8'],cwd=rt.workspace,env=rt.env,timeout=14,capture_output=True,text=True)
                        row.update(exit=p.returncode,stderr=p.stderr.strip()[:300],stdout=p.stdout.strip()[:300],provider_requests=fixture.hits)
                        row['passed']=p.returncode!=0 and fixture.hits==(1 if case=='deadline' else 2) and (case!='deadline' or 'tim' in p.stderr.lower())
                    row['service_after']=sample(rt.proc.pid)
                    row['elapsed_ms']=round((time.monotonic()-t)*1000)
                except Exception as e: row.update(passed=False,error=type(e).__name__)
                finally:
                    fixture.release.set();rt.stop();fixture.shutdown();fixture.server_close()
                with (out/'outcomes.jsonl').open('a') as f:f.write(json.dumps(row)+'\n')
if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--binary',required=True,type=Path);p.add_argument('--out',required=True,type=Path);a=p.parse_args();main(a.binary.resolve(),a.out)
