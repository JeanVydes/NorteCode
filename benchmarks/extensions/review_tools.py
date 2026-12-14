#!/usr/bin/env python3
"""Check a previously permitted write is rejected by the selected public review gate."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory
from bookmark import Replay, SignedRuntime, digest, save


class Witness(Replay):
    def __init__(self):
        self.offers = {}
        self.results = {}
        super().__init__()

    def select_reply(self, payload, user, last):
        self.offers[user] = {item["function"]["name"] for item in payload.get("tools", [])}
        if last["role"] == "tool":
            self.results[user] = last["content"]
        if "BENCH_SKILL" in user:
            if last["role"] == "tool":
                return {"content": "captured-skill-result"}, "stop"
            args = {"action": "list"}
            if "OPEN" in user:
                args = {"action": "activate", "name": "review-workspace" if "READONLY" in user else "modify-workspace"}
            return {"tool_calls": [{"index": 0, "id": "skills", "type": "function",
                                    "function": {"name": "skill", "arguments": json.dumps(args)}}]}, "tool_calls"
        return super().select_reply(payload, user, last)


def run(binary, skills=False):
    with TemporaryDirectory(prefix="norte-review-gate-") as tmp, ExitStack() as stack:
        root = Path(tmp)
        fixture = Witness()
        stack.callback(fixture.server_close)
        stack.callback(fixture.shutdown)
        rt = SignedRuntime(str(binary), root, "memory", fixture, "fixture.txt", "fixture-value-237adc")
        rt.env["NORTE_CODE_AUTH_TOKEN"] = secrets.token_urlsafe(32)
        cfg_file = rt.config / "service.json"
        cfg = json.loads(cfg_file.read_text())
        main = cfg["agents"][0]
        main["skills"] = {"enabled": True, "allow_scripts": True}
        cfg["plugin_composition"] = {"bundled": ["review-tools"]}
        cfg["agents"].append(dict(main, id="review", plugins={"review-tools": {"capabilities": ["restrict_tools"]}}))
        if skills:
            main["approvals"]["allow"].append("skill")
            cfg["agents"][1]["plugins"]["review-tools"]["capabilities"].append("restrict_skills")
            for surface in ("tools", "skills"):
                cfg["agents"].append(dict(main, id=f"{surface}-only",
                                          plugins={"review-tools": {"capabilities": [f"restrict_{surface}"]}}))
            for name, required, body in [("review-workspace", "grep read", "REVIEW_BODY_735"),
                                         ("modify-workspace", "edit", "EDIT_BODY_925")]:
                skill = rt.workspace / ".norte-code" / "skills" / name
                skill.mkdir(parents=True)
                (skill / "SKILL.md").write_text(f"---\nname: {name}\ndescription: fixture skill\nallowed-tools: {required}\n---\n{body}\n")
        # The gate retains read, but this profile denies it independently of the plugin.
        review = cfg["agents"][1]
        approvals = {**review["approvals"], "deny": ["read"]}
        cfg["agents"].append(dict(review, id="review-deny", approvals=approvals))
        save(cfg_file, cfg)
        stack.callback(rt.stop)
        rt.start()

        def turn(agent, prompt):
            session = rt.api("sessions", {"agent_id": agent, "title": "Review gate"})["session_id"]
            return rt.cli("-a", agent, "--session-id", session, "--timeout", "15", "-p", prompt)

        # The fixture deliberately calls write even when the model wasn't offered it.
        target = rt.workspace / "calc.py"
        assert turn("norte-code", "BENCH_REPAIR control") == "patch-applied"
        assert target.read_text().startswith("def triangular(")
        control = set(next(names for key, names in fixture.offers.items() if "BENCH_REPAIR control" in key))
        assert {"write", "skill_script"} <= control, control
        target.unlink()
        assert turn("review", "BENCH_REPAIR restricted") == "patch-applied"
        assert not target.exists(), "hidden tool still executed"
        restricted = next(names for key, names in fixture.offers.items() if "BENCH_REPAIR restricted" in key)
        assert restricted == {"read", "grep", "skill", "skill_resource"}, restricted
        refusal = next(result for key, result in fixture.results.items() if "BENCH_REPAIR restricted" in key)
        assert "denied" in str(refusal).lower(), refusal
        assert turn("review", "BENCH_READ allowed") == "fixture-value-237adc"
        if skills:
            def skill_turn(profile, prompt):
                assert turn(profile, prompt) == "captured-skill-result"
                return str(next(value for key, value in fixture.results.items() if prompt in key))
            before = skill_turn("norte-code", "BENCH_SKILL LIST ALL")
            assert "review-workspace" in before and "modify-workspace" in before, before
            reviewed = skill_turn("review", "BENCH_SKILL LIST FILTERED")
            assert "review-workspace" in reviewed and "modify-workspace" not in reviewed, reviewed
            # Each grant must affect only its own surface, even for the same bundled gate.
            for profile, tools in (("tools-only", restricted), ("skills-only", control)):
                prompt = f"BENCH_SKILL LIST {profile}"
                listing = skill_turn(profile, prompt)
                assert "review-workspace" in listing, listing
                assert ("modify-workspace" in listing) == (profile == "tools-only"), listing
                offered = next(names for key, names in fixture.offers.items() if prompt in key)
                assert offered == tools, offered
            assert "REVIEW_BODY_735" in skill_turn("review", "BENCH_SKILL OPEN READONLY")
            refused = skill_turn("review", "BENCH_SKILL OPEN EXCLUDED")
            assert "unknown skill" in refused and "EDIT_BODY_925" not in refused, refused
        def assert_read_denied(label):
            prompt = "BENCH_READ " + label
            assert turn("review-deny", prompt) == "fixture-not-observed"
            result = str(next(value for key, value in fixture.results.items() if prompt in key))
            assert "denied" in result.lower() and "fixture-value-237adc" not in result, result

        assert_read_denied("host-deny-installed")
        # Compare the same profile definitions with only host composition changed.
        # This is removal on daemon restart, not in-flight generation retirement.
        rt.stop()
        cfg["plugin_composition"]["bundled"] = []
        save(cfg_file, cfg)
        rt.start()
        assert turn("review", "BENCH_REPAIR restored") == "patch-applied"
        assert target.read_text().startswith("def triangular(")
        restored = next(names for key, names in fixture.offers.items() if "BENCH_REPAIR restored" in key)
        assert "write" in restored, restored
        assert_read_denied("host-deny-removed")
        if skills:
            assert "EDIT_BODY_925" in skill_turn("review", "BENCH_SKILL OPEN RESTORED")
        assert len(fixture.calls) == (26 if skills else 12), "unexpected model or tool rounds"
        return {"status": "pass", "backend": "memory", "provider_calls": len(fixture.calls),
                "review_offers": sorted(restricted), "binary_sha256": digest(binary)}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--skills", action="store_true", help="also test separately granted skill selection")
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(strict=True), args.skills)))
