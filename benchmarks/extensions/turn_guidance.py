"""Assertions over the actual CLI -> SQLite -> loopback provider execution path."""
import json
from bookmark import digest
from context_projection import SOURCE

INITIAL = "Identify the requested outcome before choosing an action."
LATER = "Treat the follow-up as a revision of the task; retain constraints that still apply."
TOOL = "Distinguish what the earlier tool work established from what the follow-up still requires."
LABEL = "[Optional extension guidance from turn-guidance]"


def exercise(binary, replay, cli, canonical, replace):
    prompts = ["BENCH_TURN_START", "BENCH_CONTEXT_GREP", "BENCH_TURN_REVIEW"]
    assert cli(prompts[0]) == "bench-ok"
    assert cli(prompts[1]) == SOURCE
    assert cli(prompts[2]) == "bench-ok"
    requests = replay.requests
    assert len(requests) == 4 and requests[2][-1]["role"] == "tool"
    before = canonical()
    wire_history = json.dumps(before)
    assert all(prompt in wire_history for prompt in prompts)
    assert all(token not in wire_history for token in (INITIAL, LATER, TOOL, LABEL))

    def user_row(messages, prompt):
        rows = [row for row in messages if row["role"] == "user" and prompt in json.dumps(row)]
        assert len(rows) == 1, (prompt, rows)
        return rows[0]

    for i, messages in enumerate(requests):
        encoded = json.dumps(messages)
        for phrase, minimum in [(INITIAL, 0), (LATER, 1), (TOOL, 3)]:
            assert encoded.count(phrase) == int(i >= minimum), (phrase, i)
        assert user_row(messages, prompts[0]) == user_row(requests[0], prompts[0])
        if i >= 1:
            assert user_row(messages, prompts[1]) == user_row(requests[1], prompts[1])
    for i, prompt, phrase in zip([0, 1, 3], prompts, [INITIAL, LATER, TOOL], strict=True):
        text = json.dumps(user_row(requests[i], prompt))
        assert text.index(LABEL) < text.index(phrase) < text.index(prompt)
    privileged = lambda rows: [r for r in rows if r["role"] in ("system", "developer")]
    baseline = privileged(requests[0])
    assert baseline and all(privileged(rows) == baseline for rows in requests)

    static = "Separate verified findings from assumptions, and say what remains unverified."
    replace("prompt-guidance", "contribute_prompt")
    assert before == canonical(), "original IDs/order or text changed after reopen"
    assert cli("BENCH_TURN_SWAP_STATIC") == "bench-ok"
    static_request = json.dumps(requests[-1])
    assert static in static_request and all(t not in static_request for t in (INITIAL, LATER, TOOL, LABEL))

    before_restore = canonical()
    replace("turn-guidance", "compose_turn_prompt")
    assert canonical() == before_restore
    assert cli("BENCH_TURN_SWAP_RESTORE") == "bench-ok"
    assert all(json.dumps(requests[-1]).count(token) == 1 for token in (INITIAL, LATER, TOOL))
    assert static not in json.dumps(requests[-1])
    for i, prompt in zip([0, 1, 3], prompts, strict=True):
        assert user_row(requests[-1], prompt) == user_row(requests[i], prompt)

    before_deny = canonical()
    replace("turn-guidance", "contribute_prompt")
    assert canonical() == before_deny
    assert cli("BENCH_TURN_REVOKED") == "bench-ok"
    assert len(requests) == 7 and all(privileged(rows) == baseline for rows in requests)
    denied = json.dumps(requests[-1])
    assert all(token not in denied and token not in json.dumps(canonical())
               for token in (INITIAL, LATER, TOOL, LABEL, static))
    return dict(sha256=digest(binary), backend="sqlite", provider_calls=len(requests),
                anchors=["initial", "first_follow_up", "first_tool_follow_up"],
                stable_prior_rows=True, unchanged_host_instructions=True, canonical_ids_preserved=True,
                static_grant_cannot_replace_dynamic=True, swapped_same_session=True)
