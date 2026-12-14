"""Closed-loop independent RAEP sessions. Synthetic replies; no host tools."""
import concurrent.futures as futures
import json
import math
import threading
import time
import uuid
import urllib.error

TERMINAL = {"COMPLETED", "FAILED", "STOPPED", "CANCELLED"}
NS = 1_000_000


def measure(rt, replay, session, controller, stream, kind):
    turn = str(uuid.uuid4())
    start = time.monotonic_ns()
    clock = lambda: round((time.monotonic_ns() - start) / NS, 3)
    row = {"kind": kind, "turn_id": turn, "session": session,
           "start_ns": start, "passed": False}
    prompt = "BENCH_WAIT_STREAM" if kind == "cancel" else "BENCH_PLAIN"
    try:
        ack = rt.command(session, "USER_INPUT",
                         {"prompt": prompt, "queue_policy": "reject"}, controller, turn)
        row["acked"] = ack.get("accepted") is True
        row["ack_ms"] = clock()
        if not row["acked"]:
            raise ValueError("input rejected")
        if kind == "cancel":
            if not replay.waiting.wait(5):
                raise ValueError("fixture did not open stalled stream")
            row["cancel_sent_ms"] = clock()
            reply = rt.command(session, "CANCEL_TURN", {}, controller, turn)
            row["cancel_acked"] = reply.get("accepted") is True
            if not row["cancel_acked"]:
                raise ValueError("cancel rejected")
        text = []
        for _ in range(2048):
            line = stream.readline()
            if not line:
                raise ValueError("controller stream closed before terminal")
            if not line.startswith(b"data:"):
                continue
            event = json.loads(line[5:])
            if event.get("turn_id") != turn:
                continue
            payload = event.get("payload", {})
            if event["type"] == "TOKEN_DELTA" and payload.get("channel","").lower()=="text" and payload.get("delta"):
                row.setdefault("visible_ms", clock())
                text.append(payload["delta"])
            if event["type"] == "TURN_STATE_CHANGED" and payload.get("state") in TERMINAL:
                row["state"] = payload["state"]
                row["terminal_ms"] = clock()
                if kind == "cancel":
                    row["cancel_to_terminal_ms"] = round(row["terminal_ms"] - row["cancel_sent_ms"],3)
                    row["passed"] = row["state"] == "CANCELLED" and not text
                else:
                    row["passed"] = row["state"] == "COMPLETED" and "".join(text) == "bench-ok"
                break
        if not row["passed"]:
            raise ValueError("wrong terminal or visible reply")
    except urllib.error.HTTPError as exc:
        row["http_status"]=exc.code
        # Persist a fixed protocol error category only. Do not record response bodies.
        with exc:
            raw=exc.read(16384)
        try:
            frame=json.loads(raw)
            code=frame.get("payload",{}).get("code")
            if code in ("SESSION_BUSY","TURN_NOT_ACTIVE","IDEMPOTENCY_CONFLICT","RESPONSE_NOT_RETAINED"):
                row["error_code"]=code
        except (ValueError, AttributeError):
            pass
        row["error_class"]="HTTPError"
    except Exception as exc:
        row["error_class"] = type(exc).__name__
        row["error"] = str(exc)[:160]
    finally:
        row["end_ns"] = time.monotonic_ns()
    return row


def exercise(rt, replay, width, rounds):
    # Session creation, controller attachment, and one warm turn per session are excluded.
    sessions = [rt.api("sessions",{"agent_id":"norte-code","title":"load-fixture"})["session_id"]
                for _ in range(width)]
    ready = threading.Barrier(width, timeout=30)

    def lane(index, session):
        rows = []
        try:
            with rt.controller(session) as (identity, stream):
                def next_turn(kind, iteration):
                    row = measure(rt,replay,session,identity,stream,kind)
                    row.update(lane=index,iteration=iteration)
                    rows.append(row)
                    return row["passed"]
                if not next_turn("warm", -1):
                    raise ValueError("warm turn failed")
                ready.wait()
                for i in range(rounds):
                    if not next_turn("plain", i):
                        break
        except Exception as exc:
            ready.abort()
            rows.append({"kind":"lane_error","lane":index,"passed":False,
                         "error_class":type(exc).__name__,"error":str(exc)[:160]})
        return rows

    with futures.ThreadPoolExecutor(max_workers=width) as pool:
        return [r for rows in pool.map(lane,range(width),sessions) for r in rows]


def cancel_reuse(rt, replay, rounds):
    """Separate from throughput. Require the same session accept a replacement while the fixture is stalled."""
    session = rt.api("sessions",{"agent_id":"norte-code","title":"release-fixture"})["session_id"]
    rows = []
    with rt.controller(session) as (identity, stream):
        for i in range(rounds):
            replay.waiting.clear()
            replay.release.clear()
            try:
                for kind in ("cancel","replacement"):
                    row = measure(rt,replay,session,identity,stream,kind)
                    row.update(iteration=i,lane=0)
                    rows.append(row)
                    if not row["passed"]:
                        return rows
            finally:
                replay.release.set()
            # Ensure the previous provider fixture has observed release before rearming.
            if not replay.drained.wait(5):
                rows.append({"kind":"lane_error","passed":False,"error":"fixture did not release"})
                break
    return rows


def distribution(values):
    if not values:
        return None
    values=sorted(values)
    return {"n":len(values),**{f"p{int(100*p)}":values[math.ceil(len(values)*p)-1]
                             for p in (0.5,0.95)}, "max":values[-1]}


def summarize(rows, width, rounds):
    work=[r for r in rows if r["kind"]=="plain"]
    good=[r for r in work if r["passed"]]
    summary={"expected":width*rounds,"attempted":len(work),"correct":len(good),
             "warm_correct":sum(r["passed"] for r in rows if r["kind"]=="warm"),
             "ack_ms":distribution([r["ack_ms"] for r in good]),
             "visible_ms":distribution([r["visible_ms"] for r in good]),
             "terminal_ms":distribution([r["terminal_ms"] for r in good])}
    if work:
        elapsed=(max(r["end_ns"] for r in work)-min(r["start_ns"] for r in work))/1e9
        summary["elapsed_s"]=round(elapsed,6)
        summary["correct_turns_per_s"]=round(len(good)/elapsed,3)
        marks=sorted((r[key],delta) for r in work for key,delta in (("start_ns",1),("end_ns",-1)))
        active=peak=0
        for _,delta in marks:
            active+=delta
            peak=max(peak,active)
        summary["peak_client_turns_in_flight"]=peak
    return summary
