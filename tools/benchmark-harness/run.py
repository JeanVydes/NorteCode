#!/usr/bin/env python3
"""Run real isolated Norte Code subprocesses with an explicitly replayed model."""
import argparse, hashlib, json, math, os, platform, random, shutil, subprocess, sys, tempfile, time
from collections import defaultdict
from pathlib import Path
from cases import run_case
from replay import Replay
from runtime import Runtime, save
ROOT = Path(__file__).resolve().parents[2]

def git(*args):
    return subprocess.check_output(['git', '-C', str(ROOT), *args]).strip()

def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()

def tree_digest(paths):
    h = hashlib.sha256()
    for rel in sorted(paths):
        path = ROOT / rel
        if path.is_file():
            h.update(str(rel).encode() + b'\x00' + bytes.fromhex(digest(path)))
    return h.hexdigest()

def sample(pid):
    try:
        values = {k: int(v.strip().split()[0]) for k, v in (line.split(':', 1) for line in Path(f'/proc/{pid}/status').read_text().splitlines()) if k in {'VmRSS', 'VmHWM', 'Threads'}}
        stat = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
        return {'rss_kib': values.get('VmRSS'), 'high_water_kib': values.get('VmHWM'), 'threads': values.get('Threads'), 'cpu_ticks': int(stat[11]) + int(stat[12])}
    except (OSError, ValueError):
        return {}

def report(rows):
    groups = defaultdict(list)
    for r in rows:
        groups[r['case']].append(r)
    result = {}
    for k, items in groups.items():
        passed = [r for r in items if r['passed']]
        times = sorted((r['elapsed_ms'] for r in passed))

        def q(p):
            return round(times[math.ceil(len(times) * p) - 1], 3) if times else None
        ms = sum(times)
        turns = sum((r.get('turns', 0) for r in passed))
        result[k] = {'passed': len(passed), 'attempts': len(items), 'p50_ms': q(0.5), 'p95_ms': q(0.95), 'turns_per_second': round(turns * 1000 / ms, 3) if turns and ms else None}
    return result

def main():
    p = argparse.ArgumentParser()
    p.add_argument('--binary', required=True, type=Path)
    p.add_argument('--out', required=True, type=Path)
    p.add_argument('--plan', type=Path, default=ROOT / 'benchmarks/workloads/local-v1.json')
    p.add_argument('--iterations', type=int)
    p.add_argument('--cases', nargs='+')
    p.add_argument('--backend', choices=['sqlite', 'jsonl'], default='sqlite')
    args = p.parse_args()
    binary = args.binary.resolve(strict=True)
    plan = json.loads(args.plan.read_text())
    n = args.iterations if args.iterations is not None else plan['iterations']
    cases = args.cases or plan['cases']
    if not 1 <= n <= 100 or set(cases) - set(plan['cases']):
        p.error('invalid cases or iteration count')
    args.out.mkdir(parents=True, exist_ok=False)
    rows = []
    meta = {'schema': 1, 'checkout_head': git('rev-parse', 'HEAD').decode(), 'tracked_diff_sha256': hashlib.sha256(git('diff', 'HEAD', '--', '*.rs', 'Cargo.toml', 'Cargo.lock')).hexdigest(), 'binary_sha256': digest(binary), 'binary_version': subprocess.check_output([binary, '--version'], text=True).strip(), 'plan_sha256': digest(args.plan), 'seed': plan['seed'], 'cases': cases, 'iterations': n, 'backend': args.backend, 'platform': platform.system() + ' ' + platform.release(), 'architecture': platform.machine(), 'available_cpus': len(os.sched_getaffinity(0)), 'clock_ticks_per_second': os.sysconf('SC_CLK_TCK'), 'python': platform.python_version(), 'provider': 'deterministic loopback SSE; no model inference or token estimates', 'started_utc': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())}
    sources = git('ls-files', '--cached', '--others', '--exclude-standard', '-z', '--', '*.rs', 'Cargo.toml', '**/Cargo.toml', 'Cargo.lock', 'default/*').split(b'\x00')
    meta['source_inputs_sha256'] = tree_digest([os.fsdecode(s) for s in sources if s])
    meta['runner_sha256'] = tree_digest((p.relative_to(ROOT) for p in Path(__file__).resolve().parent.glob('*.py')))
    save(args.out / 'metadata.json', meta)
    replay = Replay()
    rng = random.Random(plan['seed'])
    token = f'fixture-value-{rng.getrandbits(64):016x}'
    try:
        with tempfile.TemporaryDirectory(prefix='norte-bench-') as tmp, (args.out / 'samples.jsonl').open('w') as output:
            pinned = Path(tmp) / 'norte'
            try:
                os.link(binary, pinned)
            except OSError:
                shutil.copy2(binary, pinned)
            if digest(pinned) != meta['binary_sha256']:
                raise RuntimeError('binary changed mid-start: rebuild and retry')
            rt = Runtime(str(pinned), Path(tmp), args.backend, replay, plan['fixture_file'], token)
            try:
                rt.start()
                for iteration in range(n):
                    order = list(cases)
                    rng.shuffle(order)
                    for name in order:
                        before = sample(rt.proc.pid)
                        pid = rt.proc.pid
                        with replay.lock:
                            offset = len(replay.calls)
                        start = time.monotonic_ns()
                        r = {'case': name, 'iteration': iteration}
                        try:
                            r.update(run_case(name, (rt, replay, plan, token)))
                            r['passed'] = True
                        except Exception as err:
                            r.update(passed=False, error=str(err)[:500].replace(tmp, '<temporary>'))
                        r['elapsed_ms'] = (time.monotonic_ns() - start) / 1000000.0
                        after = sample(rt.proc.pid) if rt.proc else {}
                        r['service_before'] = before
                        r['service_after'] = after
                        r['same_process'] = rt.proc is not None and rt.proc.pid == pid
                        with replay.lock:
                            r['provider_requests'] = list(replay.calls[offset:])
                        output.write(json.dumps(r) + '\n')
                        output.flush()
                        rows.append(r)
            finally:
                rt.stop()
    finally:
        replay.release.set()
        replay.shutdown()
        replay.server_close()
    save(args.out / 'summary.json', report(rows))
    return 0 if all((r['passed'] for r in rows)) else 1
if __name__ == '__main__':
    sys.exit(main())
