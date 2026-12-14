"""Real CLI input, controller SESSION_COMPACT, SQLite reopen and captured loopback model calls."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory

from bookmark import SignedRuntime, digest, save
from context_projection import Witness, sequential_controller

OWNER = "context-compaction"
SELECT = "context.summary"
CAP = "guide_compaction_summary"
SELECTED = "Prepare a verification-first handoff."
LEGACY = "Write a concise handoff for the assistant"
TASK = "BENCH_SUMMARY_SOURCE_TASK"
NEXT = "BENCH_SUMMARY_REOPEN"
ANSWER = "Synthetic handoff result for the next assistant."


class SummaryWitness(Witness):
    def __init__(self):
        self.payloads = []
        super().__init__()

    def select_reply(self, payload, user, last):
        self.payloads.append(payload)
        if SELECTED in user or LEGACY in user:
            self.requests.append(payload["messages"])
            return {"content": ANSWER}, "stop"
        return super().select_reply(payload, user, last)


def exercise(binary, mode):
    with TemporaryDirectory(prefix="norte-summary-recipe-") as folder, ExitStack() as cleanup:
        replay = SummaryWitness()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), Path(folder), "sqlite", replay, "fixture.txt", "fixture")
        rt.env["NORTE_CODE_AUTH_TOKEN"] = secrets.token_urlsafe(32)
        config_path = rt.config / "service.json"
        cfg = json.loads(config_path.read_text())
        cfg["plugin_composition"] = {"bundled": [OWNER]}
        if mode != "legacy":
            cfg["plugin_composition"]["strategies"] = {SELECT: OWNER}
        agent = cfg["agents"][0]
        agent["plugins"] = {OWNER: {"capabilities": [] if mode == "denied" else [CAP]}}
        save(config_path, cfg)
        cleanup.callback(rt.stop)
        rt.start()
        sid = rt.api("sessions", {"agent_id": "norte-code", "title": "summary recipe"})["session_id"]

        def cli(text):
            return rt.cli("--session-id", sid, "--timeout", "12", "-p", text)

        def command(kind, payload):
            with sequential_controller(rt, sid) as controller:
                return rt.command(sid, kind, payload, controller.client)["events"]

        def history():
            events = command("HISTORY_GET", {"limit": 64, "include_rewound": False})
            return next(e["payload"]["items"] for e in events if e["type"] == "HISTORY_PAGE")

        assert cli(TASK) == "bench-ok"
        before = history()
        assert len(replay.payloads) == 1
        events = command("SESSION_COMPACT", {})
        scratch_calls = len(replay.payloads) - 1
        rendered = json.dumps(events)
        after = history()
        if mode == "denied":
            assert scratch_calls == 0, rendered
            assert before == after and "summary strategy unavailable" in rendered, rendered
        else:
            assert scratch_calls == 1, rendered
            scratch = replay.payloads[-1]
            marker, excluded = (SELECTED, LEGACY) if mode == "selected" else (LEGACY, SELECTED)
            assert scratch["messages"][-1]["role"] == "user"
            assert marker in json.dumps(scratch["messages"][-1]) and excluded not in json.dumps(scratch)
            assert not scratch.get("tools") and TASK in json.dumps(scratch["messages"][:-1])
            assert ANSWER in rendered, rendered
            ids = {row["id"] for row in after if row.get("id")}
            assert all(row["id"] in ids for row in before if row.get("id")), (before, after)
        rt.stop()
        rt.start()
        assert after == history()
        assert cli(NEXT) == "bench-ok"
        follow = replay.payloads[-1]["messages"]
        assert (ANSWER in json.dumps(follow)) == (mode != "denied")
        if mode == "selected":
            previous = history()
            rt.stop()
            agent["plugins"][OWNER]["capabilities"] = []
            save(config_path, cfg)
            rt.start()
            calls = len(replay.payloads)
            denied = command("SESSION_COMPACT", {})
            assert "summary strategy unavailable" in json.dumps(denied)
            assert len(replay.payloads) == calls and history() == previous
        return {"mode": mode, "scratch_calls": scratch_calls, "total_calls": len(replay.payloads),
                "reopened": True}


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--binary", type=Path, required=True)
    a = p.parse_args()
    binary = a.binary.resolve(strict=True)
    print(json.dumps({"sha256": digest(binary), "cases": [exercise(binary, mode) for mode in
                                                         ("selected", "denied", "legacy")]}))
