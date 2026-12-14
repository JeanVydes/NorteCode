"""Bounded live synthetic storage benchmark; workspace-confined read is the only tool."""
import argparse, concurrent.futures, hashlib, json, os, platform, shutil, subprocess, sys, tempfile, time
from pathlib import Path
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'tools/benchmark-harness'))
from runtime import Runtime, save
from run import sample
sys.path.insert(0,str(ROOT/"tools/terminal-bench-adapter/harbor_norte_agent"))
from catalogue import select_route
SEED = 20741
TOKEN = hashlib.sha256(str(SEED).encode()).hexdigest()[:16]
def run(binary,out,provider,model,providers,models,credential):
    out.mkdir(exist_ok=False,parents=True)
    with binary.open('rb') as f: digest=hashlib.file_digest(f,'sha256').hexdigest()
    save(out/'metadata.json',dict(provider=provider, model=model, seed=SEED, binary_sha256=digest, host=platform.machine(), kernel=platform.release(), cpu_affinity=len(os.sched_getaffinity(0)), git=subprocess.check_output(['git','rev-parse','HEAD'],cwd=ROOT,text=True).strip(), max_turns=14, max_iterations=2, max_attempts=0))
    def record(row):
        with (out/'outcomes.jsonl').open('a') as f: f.write(json.dumps(row)+'\n')
    for backend in ('memory','jsonl','sqlite'):
        with tempfile.TemporaryDirectory(prefix='norte-synthetic-') as tmp:
            rt=Runtime(binary,Path(tmp),backend,type('Unused',(),{'server_port':1})(),'fixture.txt',TOKEN)
            save(rt.config/'providers.json',providers)
            save(rt.config/'models.json',models)
            save(rt.config/'service.json',{'version':1,'default_agent':'norte-code','agents':[{'id':'norte-code','name':'Synthetic benchmark','default_provider':provider,'default_model':model,'system_prompt':'Complete only the synthetic user task. Return short plain text. Use read only for fixture.txt if requested.','max_iterations':2,'retry':{'max_attempts':0},'skills':{'enabled':False},'tools':{'enabled':['read'],'confinement':{'workspace_only':True}},'approvals':{'allow':['read']}}]})
            for k in ('ALL_PROXY','HTTP_PROXY','HTTPS_PROXY','NO_PROXY'): rt.env.pop(k,None)
            def turn(case,prompt,expected,sid=None):
                t=time.monotonic(); before=sample(rt.proc.pid)
                cmd=[str(binary),'-p',prompt,'--timeout','40']+(['--session-id',sid] if sid else [])
                p=subprocess.run(cmd,cwd=rt.workspace,env=rt.env,capture_output=True,text=True,timeout=50)
                text=p.stdout.strip(); combined=(text+' '+p.stderr).lower()
                category=next((k for k in ('429','rate limit','unauthorized','401','403','402','quota','timeout','dns','transport','connection','model not found') if k in combined),None)
                row=dict(backend=backend,case=case,elapsed_ms=round((time.monotonic()-t)*1000),exit=p.returncode,passed=text==expected and p.returncode==0,error_class=category, stdout_bytes=len(p.stdout.encode()), matched=text==expected)
                row.update(service_before=before,service_after=sample(rt.proc.pid))
                record(row)
                if not row['passed']: raise RuntimeError('Stopped on first unsuccessful live turn: '+json.dumps(row))
            try:
                rt.start(service_env=credential)
                sid=rt.api('sessions',{'agent_id':'norte-code','title':'Synthetic marker'})['session_id']
                turn('plain','Remember the marker ALPINE-73. Return exactly ALPINE-73.','ALPINE-73',sid)
                turn('tool_read','Read fixture.txt in this workspace using the read tool. Return only the text in the file.',TOKEN)
                with concurrent.futures.ThreadPoolExecutor(2) as pool:
                    jobs=[pool.submit(turn,'parallel_'+str(i),'Return exactly '+w+'.',w) for i,w in enumerate(('LIME','PEAR'))]
                    for j in jobs: j.result()
                rt.stop();rt.start(service_env=credential)
                restored=sid in json.dumps(rt.api('sessions'))
                record(dict(backend=backend,case='restart_visibility',passed=restored==(backend!='memory'),restored=restored))
                if backend!='memory' and restored: turn('resume','What was the marker? Return just the marker.', 'ALPINE-73',sid)
            finally: rt.stop()
if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--binary',required=True,type=Path);p.add_argument('--out',required=True,type=Path)
    for opt in ('providers-file','models-file','provider','model','credential-env'):
        p.add_argument('--'+opt,required=True)
    a=p.parse_args()
    try: route=select_route(a.providers_file,a.models_file,a.provider,a.model,a.credential_env,os.environ)
    except (ValueError,KeyError,OSError) as exc: p.error(str(exc))
    with tempfile.TemporaryDirectory(prefix='norte-pinned-') as tmp:
        binary=Path(tmp)/'norte'
        try: os.link(a.binary.resolve(),binary)
        except OSError: shutil.copy2(a.binary.resolve(),binary)
        run(binary,a.out,a.provider,a.model,*route)
