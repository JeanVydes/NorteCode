"""Run with python3 norte-code-cli/tests/ephemeral_smoke.py /absolute/path/to/norte."""
import json
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/benchmark-harness"))
from runtime import Runtime, save

MARK = "test-only-persona-6798"

class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == "/v1/chat/completions"
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.seen.append([m["role"] for m in req["messages"] if MARK in str(m["content"])])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        chunk = {"id": "fixture", "model": "replayed", "choices": [{"index": 0, "delta": {"role":"assistant","content":"ok"}, "finish_reason":"stop"}]}
        self.wfile.write(("data: " + json.dumps(chunk) + "\n\ndata: [DONE]\n\n").encode())


def main(binary):
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider:
        provider.seen = []
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        run = Runtime(str(Path(binary).resolve()), Path(tmp), "jsonl", provider, "fixture.txt", "hello")
        config = run.config / "service.json"
        base = json.loads(config.read_text())
        base["agents"].append(dict(base["agents"][0], id="reviewer", name="Reviewer"))
        save(config, base)
        original = config.read_bytes()
        persona = Path(tmp) / "persona.json"
        save(persona, {"instructions": MARK})
        try:
            run.start()
            assert json.loads(run.cli("agents","--json")) == ["norte-code","reviewer"]
            for conflict in (["--persists"], ["--session-id", "existing"]):
                refused = subprocess.run([run.binary, "-p", "ping", "--agent-file", str(persona), *conflict], env=run.env, capture_output=True, text=True)
                assert refused.returncode != 0 and "--agent-file" in refused.stderr
            invalid = Path(tmp) / "invalid.json"
            save(invalid, {"instructions": MARK, "approvals": {}})
            refused = subprocess.run([run.binary, "-p", "ping", "--agent-file", str(invalid)], env=run.env, capture_output=True, text=True)
            assert refused.returncode != 0 and json.loads(refused.stderr)["kind"] == "configuration"
            assert not run.api("sessions")["sessions"] and not provider.seen
            for args, roles in [(["--agent-file",str(persona)],["user"]), ([],[])]:
                result = subprocess.run([run.binary,"-a","reviewer","-p","-",*args],input="ping",capture_output=True,text=True,env=run.env,cwd=run.workspace,timeout=20)
                assert result.returncode == 0 and result.stdout.strip()=="ok", result.stderr
                assert provider.seen[-1] == roles, provider.seen
                assert not run.api("sessions")["sessions"]
            bad = subprocess.run([run.binary,"-p","test","--agent-file",str(persona),"--model","missing-test-model","--provider","fixture"],env=run.env,cwd=run.workspace,capture_output=True,text=True,timeout=20)
            assert bad.returncode and json.loads(bad.stderr)["kind"]
            assert not run.api("sessions")["sessions"]
            assert original == config.read_bytes()
        finally:
            run.stop()
            provider.shutdown()
        for file in (Path(tmp)/"store").rglob("*"):
            if file.is_file():
                assert MARK.encode() not in file.read_bytes(), file
        print("PASS: discovery, named agent, piped prompt, user-role overlay, sibling isolation, success/error cleanup, profile unchanged, marker absent from store")

if __name__ == "__main__":
    main(sys.argv[1])
