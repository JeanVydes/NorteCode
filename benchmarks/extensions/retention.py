"""Capture the optional retained row, protected pin and tool exchange over real CLI/RAEP and SQLite."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory

from bookmark import SignedRuntime, digest, save
from context_projection import FIXTURE_TEXT, SOURCE, sequential_controller
from summary_recipe import ANSWER, LEGACY, OWNER, SummaryWitness

CAP = "select_compaction_retention"
SELECT = "context.retention"
FIRST, SKIP, PIN, RECENT, NEXT = ("BENCH_ORIGINAL_GOAL", "BENCH_DISCARD_OLD_DETAIL", "BENCH_CONTEXT_GREP",
                                   "BENCH_RECENT_INPUT", "BENCH_QUERY_REOPEN")


def exercise(binary, mode):
    pinned = PIN if mode == "protected" else "BENCH_PINNED_PLAIN_ROW"
    with TemporaryDirectory(prefix="norte-retention-") as d, ExitStack() as cleanup:
        replay = SummaryWitness()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), Path(d), "sqlite", replay, "fixture.txt", FIXTURE_TEXT)
        rt.env["NORTE_CODE_AUTH_TOKEN"] = secrets.token_urlsafe(32)
        config = rt.config / "service.json"
        cfg = json.loads(config.read_text())
        cfg["plugin_composition"] = {"bundled": [OWNER]}
        if mode != "legacy":
            cfg["plugin_composition"]["strategies"] = {SELECT: OWNER}
        agent = cfg["agents"][0]
        agent["plugins"] = {OWNER: {"capabilities": [] if mode == "denied" else [CAP]}}
        agent["compaction"] = {"enabled": False, "keep_recent": 2}
        agent["approvals"]["allow"].append("grep")
        save(config, cfg)
        if mode == "unknown":
            model_file = rt.config / "models.json"
            models = json.loads(model_file.read_text())
            del models["models"][0]["limit"]["context"]
            save(model_file, models)
        cleanup.callback(rt.stop)
        rt.start()
        sid = rt.api("sessions", {"agent_id": "norte-code", "title": "retention"})["session_id"]

        def cli(text):
            return rt.cli("--session-id", sid, "--timeout", "12", "-p", text)

        def command(kind, payload):
            with sequential_controller(rt, sid) as controller:
                return rt.command(sid, kind, payload, controller.client)["events"]

        def history():
            return next(e["payload"]["items"] for e in command("HISTORY_GET", {"limit": 64})
                        if e["type"] == "HISTORY_PAGE")

        for text in (FIRST, SKIP, pinned, RECENT):
            assert cli(text) == (SOURCE if text == PIN else "bench-ok")
        before = history()
        pin = next(r["turn_id"] for r in before if pinned in json.dumps(r))
        command("CONTEXT_PIN", {"turn_ids": [pin], "pinned": True})
        before = history()
        originals = {r["id"] for r in before}
        calls = len(replay.payloads)
        assert calls == (5 if mode == "protected" else 4)
        events = command("SESSION_COMPACT", {})
        scratch = len(replay.payloads) - calls
        after = history()
        success = mode in ("selected", "legacy")
        if success:
            assert scratch == 1 and ANSWER in json.dumps(events), events
            req = replay.payloads[-1]
            assert LEGACY in json.dumps(req["messages"][-1]) and not req.get("tools")
            assert pinned not in json.dumps(req["messages"]) and SOURCE not in json.dumps(req["messages"])
            assert [r for r in after if r["id"] in originals] == before, (before, after)
        else:
            error = {"unknown": "unknown model window", "denied": "retention strategy unavailable", "protected": "protected provider continuity"}[mode]
            assert scratch == 0 and error in json.dumps(events) and before == after, events
        rt.stop()
        rt.start()
        assert history() == after
        assert cli(NEXT) == "bench-ok"
        messages = replay.payloads[-1]["messages"]
        wire = json.dumps(messages)
        assert (ANSWER in wire) == success
        assert (FIRST in wire) == (mode != "legacy")
        assert (SKIP in wire) == (not success)
        assert pinned in wire and RECENT in wire and NEXT in wire
        task_rows = [r for r in messages if r["role"] == "user"]
        recovered = [t for r in task_rows for t in (FIRST, SKIP, pinned, RECENT, NEXT) if t in json.dumps(r)]
        expected = ([FIRST] if mode != "legacy" else []) + ([] if success else [SKIP]) + [pinned, RECENT, NEXT]
        assert recovered == expected, (mode, recovered, expected)
        pinned_tools = [r for r in messages if r["role"] == "tool"]
        assert pinned_tools == [r for r in replay.payloads[calls-1]["messages"] if r["role"] == "tool"]
        return dict(mode=mode, scratch_calls=scratch, public_original_ids=len(originals),
                    oldest_input_retained=FIRST in wire, pinned_row_unchanged=True, tool_calls_preserved=len(pinned_tools), sqlite_reopen=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    print(json.dumps({"sha256": digest(binary), "cases": [exercise(binary, m) for m in
                                                         ("selected", "legacy", "denied", "unknown", "protected")]}))
