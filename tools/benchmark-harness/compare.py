#!/usr/bin/env python3
"""Compare correctness before timing; never interpret unmatched runs as a speedup."""
import argparse, json
from pathlib import Path

def read(root, name):
    return json.loads((root / name).read_text())

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('baseline', type=Path)
    parser.add_argument('candidate', type=Path)
    args = parser.parse_args()
    a, b = (read(root, 'metadata.json') for root in (args.baseline, args.candidate))
    keys = ('plan_sha256', 'backend', 'seed', 'iterations', 'runner_sha256', 'architecture', 'available_cpus', 'platform')
    mismatches = [k for k in keys if k not in a or a.get(k) != b.get(k)]
    before, after = (read(root, 'summary.json') for root in (args.baseline, args.candidate))
    result = {}
    for case in sorted(before.keys() | after.keys()):
        x, y = (before.get(case, {}), after.get(case, {}))
        clean = x.get('passed') and x.get('passed') == x.get('attempts') == y.get('passed') == y.get('attempts')
        ratio = y['p50_ms'] / x['p50_ms'] if clean and (not mismatches) and x.get('p50_ms') else None
        result[case] = {'baseline': [x.get('passed'), x.get('attempts')], 'candidate': [y.get('passed'), y.get('attempts')], 'candidate_over_baseline_p50': round(ratio, 3) if ratio is not None else None}
    print(json.dumps({'unmatched_conditions': mismatches, 'cases': result}, indent=2))
if __name__ == '__main__':
    main()
