#!/usr/bin/env python3
"""Revoke profile grants and retire installed policies on one live SQLite service."""
import argparse
from copy import copy
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
import sqlite3
from tempfile import TemporaryDirectory
import uuid
from urllib.error import HTTPError

from bookmark import SignedRuntime, digest, save
from composition import Witness


def reload_profile(rt, config, cfg):
    # ConfigureAgent publishes the operator file. Compaction stays off throughout.
    save(config, cfg)
    change = dict(change="compaction", setting=dict(setting="enabled", enabled=False))
    kind = dict(type="configure_agent", agent_id="norte-code", change=change)
    request = str(uuid.uuid4())
    response = rt.api("commands", dict(id=request, version="1.0", type="norte_code.command",
                      timestamp=0, session_id="", payload=dict(request_id=1, kind=kind)))
    assert response["accepted"] and any(frame["type"] == "norte_code.catalog_updated"
               for frame in response["events"]), response


def run(binary):
    with TemporaryDirectory(prefix="norte-revoke-") as folder, ExitStack() as stack:
        root = Path(folder)
        fixture = Witness()
        stack.callback(fixture.server_close)
        stack.callback(fixture.shutdown)
        fixture.answer = '{"subtotal_cents":1250,"tax_cents":100,"total_cents":1349}'
        rt = SignedRuntime(str(binary), root, "sqlite", fixture, "fixture.txt", "fixture-value-237adc")
        rt.env["NORTE_CODE_AUTH_TOKEN"] = secrets.token_urlsafe(32)
        config = rt.config / "service.json"
        cfg = json.loads(config.read_text())
        profile = cfg["agents"][0]
        review, evaluator = "review-tools", "require-balanced-receipt"
        grants = {review: {"capabilities": ["restrict_tools"]},
                  evaluator: {"capabilities": ["evaluate_inference"]}}
        cfg["plugin_composition"] = {"bundled": list(grants)}
        profile.update(approvals={"allow": ["write"], "deny": ["read"]},
                       plugins=grants, compaction={"enabled": False})
        save(config, cfg)
        stack.callback(rt.stop)
        admin_token = secrets.token_urlsafe(32)
        rt.env["NORTE_CODE_AUTH_USERS"] = admin_token + "=admin"
        rt.start()
        del rt.env["NORTE_CODE_AUTH_USERS"]
        operator = copy(rt)
        operator.env = {"NORTE_CODE_AUTH_TOKEN": admin_token}
        service = rt.proc
        sid = rt.api("sessions", {"agent_id": "norte-code", "title": "retirement"})["session_id"]
        db = sqlite3.connect((root / "store/norte-code/sessions.db").as_uri() + "?mode=ro", uri=True)
        stack.callback(db.close)
        target = rt.workspace / "calc.py"
        outcomes = []

        def turn(phase, tool, write_visible, expected):
            start = len(fixture.requests)
            marker = "BENCH_REPAIR" if tool == "write" else "BENCH_READ"
            try:
                reply = rt.cli("--session-id", sid, "--timeout", "12", "-p", f"{marker} {phase}")
            except RuntimeError:
                if expected != "CANCELLED":
                    raise
            else:
                if expected == "COMPLETED":
                    assert reply == fixture.answer, reply
            first, follow = fixture.requests[start:]
            assert phase in str(first["messages"][-1]["content"])
            for request in (first, follow):
                names = {entry["function"]["name"] for entry in request["tools"]}
                assert ("write" in names) == write_visible and "read" not in names, names
            assistant, result = follow["messages"][-2:]
            call, = assistant["tool_calls"]
            assert call["function"]["name"] == tool and result["role"] == "tool"
            assert call["id"] == result["tool_call_id"] == "bench-" + tool
            allowed = write_visible and tool == "write"
            content = str(result["content"])
            assert ("denied" in content.lower()) != allowed and "fixture-value-237adc" not in content
            if allowed:
                assert target.read_text().startswith("def triangular(")
                target.unlink()
            else:
                assert not target.exists()
            rows = db.execute("SELECT frame FROM replay_frames WHERE session_id=? ORDER BY seq", (sid,))
            ends = [f for f in (json.loads(raw) for raw, in rows)
                    if f["type"] == "TURN_STATE_CHANGED"
                    and f["payload"]["state"] in ("CANCELLED", "FAILED", "COMPLETED")]
            assert len(ends) == len(outcomes) + 1 == len({f["turn_id"] for f in ends})
            end = ends[-1]
            assert end["session_id"] == sid and end["turn_id"] and end["payload"]["state"] == expected
            if expected == "CANCELLED":
                assert "inference policy rejected completion" in json.dumps(end.get("ext"))
            assert rt.proc is service and service.poll() is None
            outcomes.append(dict(phase=phase, tool=tool, executed=allowed, terminal=expected))

        turn("installed", "write", False, "CANCELLED")
        profile["plugins"] = {review: grants[review]}
        # Staging the file does not authorize an ordinary session owner to publish it.
        try:
            reload_profile(rt, config, cfg)
        except HTTPError as error:
            with error:
                assert error.code == 403
        else:
            raise AssertionError("non-admin published a configuration")
        turn("unpublished", "write", False, "CANCELLED")
        reload_profile(operator, config, cfg)
        turn("evaluator-revoked", "write", False, "COMPLETED")
        profile["plugins"] = {}
        reload_profile(operator, config, cfg)
        turn("both-revoked", "write", True, "COMPLETED")
        turn("host-deny", "read", True, "COMPLETED")
        profile["plugins"] = grants
        reload_profile(operator, config, cfg)
        turn("restored", "write", False, "CANCELLED")
        cfg["plugin_composition"]["bundled"] = []
        reload_profile(operator, config, cfg)
        turn("retired", "write", True, "COMPLETED")
        turn("host-deny-retired", "read", True, "COMPLETED")
        assert len(fixture.calls) == 2 * len(outcomes)
        return dict(binary_sha256=digest(binary), provider_calls=len(fixture.calls), turns=outcomes)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve(strict=True))))
