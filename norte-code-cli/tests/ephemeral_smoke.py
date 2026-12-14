"""Exercise the real CLI and service against an inert loopback HTTP provider. No live keys."""
import json
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/benchmark-harness"))
from runtime import Runtime, save

MARK = "session-private-definition-6798"

class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == "/v1/chat/completions"
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.seen.append((req["model"],[m["role"] for m in req["messages"] if MARK in str(m.get("content"))], [t["function"]["name"] for t in req.get("tools", [])]))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        chunk = {"id":"fixture","model":"replayed","choices":[{"index":0,"delta":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}
        self.wfile.write(("data: "+json.dumps(chunk)+"\n\ndata: [DONE]\n\n").encode())

def exercise(binary,backend,provider,root):
    run = Runtime(binary, root, backend, provider, "fixture.txt", "hello")
    config = run.config / "service.json"
    base = json.loads(config.read_text())
    declared = dict(base["agents"][0],id="private-architect",name="Architect",system_prompt=MARK,tools={"enabled":["read"]})
    base["agents"].append(dict(base["agents"][0],id="reviewer",name="Reviewer"))
    save(config,base)
    original=config.read_bytes()
    custom=root/"custom.json"
    save(custom,declared)
    patch=root/"patch.json"
    save(patch,{"system_prompt":MARK,"tools":{"enabled":["read"]}})
    def cli(*args, stdin=None, ok=True):
        p=subprocess.run([binary,*args],input=stdin,capture_output=True,text=True,env=run.env,cwd=run.workspace,timeout=25)
        assert (p.returncode==0)==ok,(args,p.returncode,p.stderr)
        if ok: assert p.stdout.strip()=="ok", p.stdout
        return p
    try:
        run.start()
        assert json.loads(run.cli("agents","--json"))==["norte-code","reviewer"]
        before=len(provider.seen)
        cli("-p","-","--agent-file","-",stdin="ignored",ok=False)
        cli("-p","hello","-a","reviewer","--agent-file",str(custom),ok=False)
        cli("-p","hello","--agent-override",str(patch),ok=False)
        cli("-p","hello","--agent-file","-",stdin=json.dumps({"instructions":"obsolete"}),ok=False)
        for invalid in (
            dict(declared,id="reviewer"),  # A full definition cannot impersonate a registered agent.
            dict(declared,approvals={"allow":["shell"]}),
            dict(declared,mcpServers={"unknown":{"command":"not-a-host-command"}}),
        ):
            cli("-p","hello","--agent-file","-",stdin=json.dumps(invalid),ok=False)
        assert len(provider.seen)==before and not run.api("sessions")["sessions"]
        # Explicit model wins before host lookup; the source deliberately points to an unknown model.
        cli("-p","ping","--agent-file","-","--persists","--provider","fixture","--model","replayed",stdin=json.dumps(dict(declared,default_model="not-available")))
        model,roles,tools=provider.seen[-1]
        assert (model,roles,tools)==("replayed",["system"],["read"]),(model,roles,tools)
        s=run.api("sessions")["sessions"]
        assert len(s)==1 and s[0]["agent"]["id"]=="private-architect",s
        sid=s[0]["session_id"]
        cli("-p","ping","--session-id",sid,"-a","reviewer",ok=False)
        cli("-p","ping","-a","reviewer","--agent-override",str(patch))
        assert provider.seen[-1][1:]==(["system"],["read"]),provider.seen[-1]
        cli("-p","-","-a","reviewer",stdin="ping")
        assert provider.seen[-1][1]==[],provider.seen[-1]
        run.stop()
        run.start()
        cli("-p","ping again","--session-id",sid)
        assert provider.seen[-1][1:]==(["system"],["read"]),provider.seen[-1]
        assert json.loads(run.cli("agents","--json"))==["norte-code","reviewer"] and original==config.read_bytes()
        fail_before=len(provider.seen)
        cli("-p","hello","--agent-file",str(custom),"--model","not-in-catalog",ok=False)
        assert len(provider.seen)==fail_before and len(run.api("sessions")["sessions"])==1
    finally:
        run.stop()
    print(f"PASS {backend}: typed declaration and override, single stdin, precedence, actual system role + tool subset, isolated sibling, persisted custom identity after restart, no global writes")

def main(binary):
    binary=str(Path(binary).resolve())
    with ThreadingHTTPServer(("127.0.0.1",0),Provider) as provider:
        provider.seen=[]
        threading.Thread(target=provider.serve_forever,daemon=True).start()
        try:
            for backend in ("jsonl","sqlite"):
                with tempfile.TemporaryDirectory() as tmp:
                    exercise(binary,backend,provider,Path(tmp))
        finally:
            provider.shutdown()

if __name__=="__main__":
    main(sys.argv[1])
