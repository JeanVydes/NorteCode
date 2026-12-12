"""Real headless CLI + isolated loopback host: a bare HTTP 202 must not lose the SSE receipt.

Run: python3 -B norte-code-cli/tests/headless_receipt.py /path/to/norte
"""
import contextlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/benchmark-harness"))
from replay import Replay
from runtime import Runtime


def check(binary):
    with tempfile.TemporaryDirectory(prefix="norte-input-receipt-") as temp, contextlib.ExitStack() as cleanup:
        root = Path(temp)
        provider = Replay()
        cleanup.callback(provider.server_close)
        cleanup.callback(provider.shutdown)
        rt = Runtime(str(binary), root, "sqlite", provider, "fixture.txt", "unused")
        cleanup.callback(rt.stop)
        rt.start()
        session = rt.api("sessions", {"agent_id": "norte-code", "title": "receipt fixture"})["session_id"]
        prompt = "BENCH_PLAIN_QA_RECEIPT"
        proc = subprocess.run(
            [str(binary), "--session-id", session, "--timeout", "8", "-p", prompt],
            env=rt.env, cwd=rt.workspace, stdin=subprocess.DEVNULL,
            capture_output=True, text=True, timeout=13,
        )
        assert proc.returncode == 0 and proc.stdout.strip() == "bench-ok", (proc.returncode, proc.stderr)
        uri = (root / "store" / "norte-code" / "sessions.db").as_uri() + "?mode=ro"
        with contextlib.closing(sqlite3.connect(uri, uri=True)) as db:
            frames = [json.loads(row[0]) for row in db.execute(
                "SELECT frame FROM replay_frames WHERE json_extract(frame, '$.session_id')=? ORDER BY rowid",
                (session,),
            )]
        accepted, = [f for f in frames if f["type"] == "USER_INPUT_ACCEPTED"]
        terminal, = [f for f in frames if f["type"] == "TURN_STATE_CHANGED" and f["payload"]["state"] == "COMPLETED"]
        delta, = [f for f in frames if f["type"] == "TOKEN_DELTA" and f["payload"].get("delta") == "bench-ok"]
        assert prompt in json.dumps(accepted["payload"])
        assert accepted["turn_id"] == accepted["payload"]["turn_id"] == delta["turn_id"] == terminal["turn_id"]
        assert accepted["seq"] < delta["seq"] < terminal["seq"]
        assert len(provider.calls) == 1, "a receipt must never retry the prompt"
        print(json.dumps({"session": session, "turn": accepted["turn_id"],
                          "sequences": [accepted["seq"], delta["seq"], terminal["seq"]],
                          "provider_calls": len(provider.calls), "answer": proc.stdout.strip()}))


if __name__ == "__main__":
    check(Path(sys.argv[1]).resolve(strict=True))
