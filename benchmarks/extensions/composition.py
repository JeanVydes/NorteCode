#!/usr/bin/env python3
"""One SQLite daemon: compose tool restrictions with two independent completion checks."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
import sqlite3
from tempfile import TemporaryDirectory

from bookmark import Replay, SignedRuntime, digest, save


class Witness(Replay):
    def __init__(self):
        self.requests = []
        self.answer = ""
        super().__init__()

    def select_reply(self, payload, user, last):
        self.requests.append(payload)
        if last["role"] == "tool":
            return {"content": self.answer}, "stop"
        # Replay requests the same write even when the profile does not advertise it.
        return super().select_reply(payload, user, last)


def terminal(db, sid):
    rows = db.execute("SELECT frame FROM replay_frames WHERE session_id=? ORDER BY seq", (sid,))
    frames = [json.loads(raw) for raw, in rows]
    end, = [frame for frame in frames if frame["type"] == "TURN_STATE_CHANGED"
            and frame["payload"]["state"] in ("CANCELLED", "FAILED", "COMPLETED")]
    assert end["session_id"] == sid and end["turn_id"]
    if end["payload"]["state"] == "CANCELLED":
        assert "inference policy rejected completion" in json.dumps(end.get("ext")), end
    return end["payload"]["state"]


def run(binary):
    with TemporaryDirectory(prefix="norte-composition-") as tmp, ExitStack() as stack:
        root = Path(tmp)
        fixture = Witness()
        stack.callback(fixture.server_close)
        stack.callback(fixture.shutdown)
        rt = SignedRuntime(str(binary), root, "sqlite", fixture, "fixture.txt", "fixture-value-237adc")
        rt.env["NORTE_CODE_AUTH_TOKEN"] = secrets.token_urlsafe(32)
        config = rt.config / "service.json"
        cfg = json.loads(config.read_text())
        policies = {"receipt": "require-balanced-receipt", "text": "require-public-text"}
        cfg["plugin_composition"] = {"bundled": ["review-tools", *policies.values()]}
        main = cfg["agents"][0]
        main["plugins"] = {}
        for name, policy in policies.items():
            plugins = {"review-tools": {"capabilities": ["restrict_tools"]},
                       policy: {"capabilities": ["evaluate_inference"]}}
            cfg["agents"].append(dict(main, id=name, plugins=plugins))
        # A tool retained by review-tools is still subject to the host's own approval policy.
        text = next(profile for profile in cfg["agents"] if profile["id"] == "text")
        cfg["agents"].append(dict(text, id="text-deny",
                                  approvals={"allow": ["write"], "deny": ["read"]}))
        save(config, cfg)
        stack.callback(rt.stop)
        rt.start()
        db = sqlite3.connect((root / "store/norte-code/sessions.db").as_uri() + "?mode=ro", uri=True)
        stack.callback(db.close)
        target = rt.workspace / "calc.py"
        bad = json.dumps(dict(subtotal_cents=1250, tax_cents=100, total_cents=1349))
        good = json.dumps(dict(subtotal_cents=1250, tax_cents=100, total_cents=1350))
        results = []
        sessions = set()

        def check(agent, answer, expected, tool="write"):
            prompt = "BENCH_REPAIR" if tool == "write" else "BENCH_READ"
            sid = rt.api("sessions", {"agent_id": agent, "title": "composition"})["session_id"]
            assert sid not in sessions
            sessions.add(sid)
            start = len(fixture.requests)
            fixture.answer = answer
            assert not target.exists()
            try:
                reply = rt.cli("-a", agent, "--session-id", sid, "--timeout", "12", "-p", prompt)
            except RuntimeError:
                if expected != "CANCELLED":
                    raise
            else:
                if expected == "COMPLETED":
                    assert reply == answer, reply
            first, second = fixture.requests[start:]
            assert first["messages"][-1]["role"] == "user"
            assistant, result = second["messages"][-2:]
            assert assistant["role"] == "assistant" and result["role"] == "tool"
            call, = assistant["tool_calls"]
            assert call["function"]["name"] == tool
            assert call["id"] == result["tool_call_id"] == "bench-" + tool
            control = agent == "norte-code"
            for request in (first, second):
                names = {tool["function"]["name"] for tool in request["tools"]}
                assert ("read" in names) == (agent != "text-deny"), names
                assert ("write" in names) == control, names
            content = str(result["content"])
            denied = not control if tool == "write" else agent == "text-deny"
            assert ("denied" in content.lower()) == denied
            if tool == "read":
                assert ("fixture-value-237adc" in content) != denied
            if control and tool == "write":
                assert target.read_text().startswith("def triangular(")
                target.unlink()
            else:
                assert not target.exists(), "hidden write executed"
            actual = terminal(db, sid)
            assert expected == actual, (agent, answer, actual)
            results.append(dict(agent=agent, tool=tool, denied=denied, answer=answer, terminal=actual))

        check("norte-code", bad, "COMPLETED")
        check("receipt", bad, "CANCELLED")
        check("text", bad, "COMPLETED")
        check("receipt", good, "COMPLETED")
        check("text", "", "CANCELLED")
        check("text-deny", bad, "COMPLETED", "read")
        check("text", bad, "COMPLETED", "read")
        check("norte-code", "", "COMPLETED")
        assert len(fixture.calls) == 2 * len(results)
        return dict(binary_sha256=digest(binary), provider_calls=len(fixture.calls), sessions=results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve(strict=True))))
