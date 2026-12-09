#!/usr/bin/env python3
"""Real service, synthetic loopback inference. Never accepts a provider URL or credentials."""
import argparse
import json
import os
import platform
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TOOLS = ROOT / "tools/benchmark-harness"
sys.path.insert(0,str(TOOLS))
from replay import Replay
from run import digest, git, tree_digest, sample
from runtime import Runtime, save
from waves import cancel_reuse, distribution, exercise, summarize


class ReleaseGate(threading.Event):
    """Observe a parked fixture thread's release, not a production state or a turn metric."""
    def __init__(self):
        super().__init__()
        self.drained = threading.Event()
        self.timeouts = 0

    def clear(self):
        self.drained.clear()
        super().clear()

    def wait(self, timeout=None):
        done = super().wait(timeout)
        if not done:
            self.timeouts += 1
        self.drained.set()
        return done


def metadata(binary, widths, rounds, backends):
    paths=git("ls-files","--cached","--others","--exclude-standard","-z","--",
              "*.rs","Cargo.toml","**/Cargo.toml","Cargo.lock","default/*").split(b"\0")
    runners=[HERE/"pilot.py", HERE/"waves.py", *(TOOLS/f for f in
             ("runtime.py","replay.py","run.py","cases.py"))]
    return {"schema":1,"started_utc":time.strftime("%Y-%m-%dT%H:%M:%SZ",time.gmtime()),
            "binary_sha256":digest(binary),"checkout_head_at_measurement":git("rev-parse","HEAD").decode(),
            "build_provenance":"Separate binary fingerprint; checkout tree is observed at run time, not attested build input.",
            "tracked_source_diff":__import__("hashlib").sha256(git("diff","HEAD","--","*.rs","Cargo.toml","**/Cargo.toml","Cargo.lock")).hexdigest(),
            "source_inputs_including_untracked":tree_digest([os.fsdecode(s) for s in paths if s]),
            "bench_inputs_sha256":tree_digest([p.relative_to(ROOT) for p in runners]),
            "platform":platform.platform(),"python":platform.python_version(),"cpu_affinity_count":len(os.sched_getaffinity(0)),
            "tokio_workers":2,"loadavg_start":os.getloadavg(),"clock":"time.monotonic_ns",
            "widths":widths,"rounds_per_lane":rounds,"storage_backends":backends,
            "telemetry":"stock CLI, no injected OpenTelemetry sink, exporter, or SDK phase samples",
            "provider":"one immediate scripted Chat Completions SSE reply, localhost only; stalled stream exclusively for cancel probe",
            "oracle":"correlated opaque turn ID, COMPLETED + exact visible text, or CANCELLED + no text followed by a fresh COMPLETED on that session"}


def group(binary,backend,width,rounds,kind):
    replay=Replay()
    gate=ReleaseGate()
    replay.release=gate
    replay.drained=gate.drained
    try:
        with tempfile.TemporaryDirectory(prefix="norte-width-") as tmp:
            rt=Runtime(str(binary),Path(tmp),backend,replay,"fixture.txt","unused")
            try:
                rt.start()
                before=sample(rt.proc.pid)
                rows=exercise(rt,replay,width,rounds) if kind=="throughput" else cancel_reuse(rt,replay,rounds)
                after=sample(rt.proc.pid)
                with replay.lock:
                    replies=len(replay.calls)
                if kind=="throughput":
                    stats=summarize(rows,width,rounds)
                    expected=(rounds+1)*width
                    target=stats["correct"]==width*rounds and stats["warm_correct"]==width
                else:
                    canceled=[r for r in rows if r["kind"]=="cancel" and r["passed"]]
                    replaced=[r for r in rows if r["kind"]=="replacement" and r["passed"]]
                    stats={"pairs_expected":rounds,"cancelled":len(canceled),"replacements":len(replaced),
                           "cancel_to_terminal_ms":distribution([r["cancel_to_terminal_ms"] for r in canceled])}
                    expected=rounds*2
                    target=len(canceled)==len(replaced)==rounds
                stats.update(expected_provider_requests=expected,observed_provider_requests=replies,
                             stalled_fixture_timeouts=gate.timeouts,service_before=before,service_after=after,
                             passed=target and replies==expected and gate.timeouts==0 and all(r["passed"] for r in rows))
                return rows,stats
            finally:
                replay.release.set()
                rt.stop()
    finally:
        replay.shutdown()
        replay.server_close()


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",required=True,type=Path)
    parser.add_argument("--out",required=True,type=Path)
    parser.add_argument("--widths",nargs="+",type=int,default=[1,4,8,16])
    parser.add_argument("--backends",nargs="+",choices=["memory","jsonl","sqlite"],default=["sqlite"])
    parser.add_argument("--rounds",type=int,default=4)
    parser.add_argument("--cancel-pairs",type=int,default=3)
    args=parser.parse_args()
    if (not all(1<=w<=16 for w in args.widths) or len(set(args.widths))!=len(args.widths)
            or len(set(args.backends))!=len(args.backends) or not 1<=args.rounds<=32 or not 1<=args.cancel_pairs<=8):
        parser.error("widths 1..16 (unique); rounds 1..32, cancellation pairs 1..8; unique backends")
    binary=args.binary.resolve(strict=True)
    args.out.mkdir(parents=True,exist_ok=False)
    meta=metadata(binary,args.widths,args.rounds,args.backends)
    meta["cancel_pairs"]=args.cancel_pairs
    save(args.out/"metadata.json",meta)
    summaries=[]
    with (args.out/"samples.jsonl").open("x") as samples:
        for backend in args.backends:
            groups=[("throughput",w,args.rounds) for w in args.widths]+[("cancel_reuse",1,args.cancel_pairs)]
            for kind,width,rounds in groups:
                identity={"backend":backend,"case":kind,"width":width}
                try:
                    rows,stats=group(binary,backend,width,rounds,kind)
                except Exception as exc:
                    rows=[{"kind":"setup_error","passed":False,"error_class":type(exc).__name__,"error":str(exc)[:160]}]
                    stats={"passed":False,"expected":width*rounds}
                for r in rows:
                    samples.write(json.dumps({**identity,**r},separators=(",",":"))+"\n")
                samples.flush()
                summaries.append({**identity,**stats})
                save(args.out/"summary.json",summaries)
                print(backend,kind,width,stats.get("passed"),flush=True)
    if digest(binary)!=meta["binary_sha256"]:
        raise SystemExit("binary changed during measurement: discard result")
    return 0 if all(s["passed"] for s in summaries) else 1

if __name__=="__main__":
    sys.exit(main())
