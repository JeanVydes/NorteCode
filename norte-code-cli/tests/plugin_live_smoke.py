"""Exercise the compiled CLI and its real RAEP HTTP client. No native code is loaded."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading


def main(binary):
    seen = []
    deny = True

    class Admin(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            assert self.path == "/raep/v1/commands"
            frame = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            command = frame["payload"]["kind"]
            seen.append(command)
            if deny:
                self.send_response(403)
                self.end_headers()
                return
            kind = command["type"]
            if kind == "list_plugins":
                body = {"event": "plugin_list", "plugins": [{"name": "fixture", "enabled": False, "loaded": True}]}
            else:
                assert command == {"type":"set_plugin_enabled","name":"fixture","enabled":False}
                body = {"event": "plugin_changed", "operation": "disabled", "name": "fixture"}
            payload = json.dumps({"accepted": True, "events": [{**frame, "payload": body}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Admin)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            config = root / "norte-code"
            config.mkdir()
            native = root / "plugins"
            native.mkdir()
            file = native / "fixture.so"
            file.write_bytes(b"plain fixture bytes; never loaded")
            cli = config / "cli.json"
            cli.write_text(json.dumps({"service_url": f"http://127.0.0.1:{server.server_port}", "norte_code_skill": False}))
            env = {"HOME": str(root), "XDG_CONFIG_HOME": str(root), "NORTE_CODE_PLUGINS": str(native), "PATH": os.defpath}
            def invoke(*args):
                return subprocess.run([binary, "service", "plugins", *args], env=env, cwd=root, capture_output=True, text=True, timeout=8)
            denied = invoke("--live", "disable", "fixture")
            assert denied.returncode and file.is_file(), (denied, seen)
            assert len(seen) == 1 and seen[0]["type"] == "set_plugin_enabled"
            deny = False
            ok = invoke("--live", "disable", "fixture")
            assert ok.returncode == 0 and "disabled: fixture" in ok.stdout and file.is_file(), (ok,seen)
            assert len(seen) == 3 and seen[-1]["type"] == "list_plugins"
            cli.write_text("{")
            bad = invoke("--live", "disable", "fixture")
            assert bad.returncode and len(seen)==3 and file.is_file()
            print("PASS: real CLI denied, accepted + live status, malformed user config; no offline fallback")
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))
