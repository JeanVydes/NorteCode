"""Real CLI/SQLite, supervised inert checkpoint and fail-closed one-use activation."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import re
import secrets
from tempfile import TemporaryDirectory
import time

from bookmark import ActionError, SignedRuntime, digest, save
from context_projection import FIXTURE_TEXT, MARKER, SOURCE, UNIQUE, Witness, sequential_controller, tool_row


def run(binary, expiry):
    with TemporaryDirectory(prefix="norte-prepared-") as d, ExitStack() as cleanup:
        replay = Witness()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), Path(d), "sqlite", replay, "fixture.txt", FIXTURE_TEXT)
        rt.sample_action = lambda *_: None
        rt.env["NORTE_CODE_AUTH_TOKEN"] = secrets.token_urlsafe(32)
        path = rt.config / "service.json"
        config = json.loads(path.read_text())
        config["plugin_composition"] = {"bundled": ["context-compaction"]}
        agent = config["agents"][0]
        agent["approvals"]["allow"].append("grep")
        caps = ["read_history", "read_context", "prepare_context", "activate_context"]
        agent["plugins"] = {"context-compaction": {"capabilities": caps}}
        save(path, config)
        cleanup.callback(rt.stop)
        rt.start()
        def new():
            return rt.api("sessions", {"agent_id": "norte-code", "title": "checkpoint"})["session_id"]
        sid, foreign = new(), new()

        def turn(text):
            return rt.cli("--session-id", sid, "--timeout", "12", "-p", text)
        def action(name, arg, session=sid):
            with sequential_controller(rt, session) as c:
                return c.action(arg, name="context-" + name)
        def history():
            with sequential_controller(rt, sid) as c:
                result = rt.command(sid, "HISTORY_GET", {"limit": 64}, c.client)
            return next(e["payload"]["items"] for e in result["events"] if e["type"] == "HISTORY_PAGE")
        def pin(value):
            with sequential_controller(rt, sid) as c:
                reply = rt.command(sid, "CONTEXT_PIN", {"turn_ids": [immutable["turn_id"]], "pinned": value}, c.client)
            updated, = [f["payload"] for f in reply["events"] if f["type"] == "CONTEXT_UPDATED"]
            assert updated["pinned_turn_ids"] == ([immutable["turn_id"]] if value else [])
        def prepare(limit="1800"):
            receipt = action("prepare", limit)
            match = re.fullmatch(r"Accepted checkpoint preparation ([A-Za-z0-9_-]+)\.", receipt)
            assert match, receipt
            return match.group(1)
        def finish(ticket):
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                outcome = action("apply", ticket)
                if outcome != "Checkpoint preparation is still pending.":
                    return outcome
                time.sleep(.02)
            raise AssertionError("accepted job did not resolve")
        def reject(op):
            try:
                op()
            except ActionError as error:
                assert str(error) in {"400", "403", "404", "409", "413", "422", "429", "503"}, str(error)
            else:
                raise AssertionError("invalid operation succeeded")

        assert turn("BENCH_CONTEXT_GREP") == SOURCE
        assert turn("BENCH_PLAIN") == "bench-ok"
        immutable = next(r for r in history() if UNIQUE in json.dumps(r))
        original = tool_row(replay.requests[-1])
        before = history()
        calls = len(replay.requests)
        stale = prepare()
        reject(prepare)
        assert history() == before and len(replay.requests) == calls
        assert turn("BENCH_ADVANCE_SOURCE") == "bench-ok"
        assert tool_row(replay.requests[-1]) == original
        before = history()
        reject(lambda: finish(stale))
        cancelled = prepare()
        assert action("cancel", cancelled) == "Cancelled checkpoint preparation."
        reject(lambda: finish(cancelled))
        assert before == history() and len(replay.requests) == calls + 1
        if expiry:
            expired = prepare()
            time.sleep(31)
            reject(lambda: finish(expired))
            assert before == history()

        stale_pins = prepare()
        pin(True)
        pin(False)
        reject(lambda: finish(stale_pins))
        assert before == history() and len(replay.requests) == calls + 1

        ticket = prepare()
        pin(False)  # A no-op must not revoke a valid checkpoint.
        reject(lambda: action("apply", ticket, foreign))
        assert finish(ticket) == "Activated prepared context revision 1."
        reject(lambda: finish(ticket))
        assert before == history() and len(replay.requests) == calls + 1
        assert turn("BENCH_PREPARED_APPLIED") == "bench-ok"
        projected = tool_row(replay.requests[-1])
        assert projected["tool_call_id"] == original["tool_call_id"]
        assert MARKER in json.dumps(projected) and UNIQUE not in json.dumps(projected)
        assert immutable in history()

        pin(True)
        assert action("activate", "3072").startswith("No activation: protected visible text")
        assert turn("BENCH_PINNED") == "bench-ok"
        assert tool_row(replay.requests[-1]) == original
        pin(False)
        assert turn("BENCH_UNPINNED") == "bench-ok"
        assert tool_row(replay.requests[-1]) == original
        assert immutable in history()
        # The extra turns grow the protected prefix past the original budget.
        assert action("prepare", "1800").startswith("No activation: protected visible text")
        assert finish(prepare("3072")) == "Activated prepared context revision 2."
        assert turn("BENCH_REAUTHORIZED") == "bench-ok"
        assert MARKER in json.dumps(tool_row(replay.requests[-1]))
        abandoned = prepare("3072")
        before = history()
        rt.stop()
        caps.remove("prepare_context")
        save(path, config)
        rt.start()
        reject(lambda: finish(abandoned))
        reject(lambda: prepare("3072"))
        assert before == history()
        assert turn("BENCH_RESTART_REVOKED") == "bench-ok"
        assert tool_row(replay.requests[-1]) == original and immutable in history()
        return dict(sha256=digest(binary), provider_calls=len(replay.requests), stale_rejected=True,
                    cancelled_rejected=True, double_prepare_rejected=True, foreign_rejected=True,
                    expired_rejected=expiry, one_use=True, restart_and_missing_grant_rejected=True,
                    pin_aba_rejected=True, unpin_inert=True, canonical_tool_id=immutable["id"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--expiry", action="store_true", help="also wait past the real 30-second TTL")
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(strict=True), args.expiry)))
