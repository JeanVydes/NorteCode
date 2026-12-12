#!/usr/bin/env python3
"""Paired absent/resident plugin matrix over the exact same real SDK OTel host and service workloads."""
import argparse
import json
from pathlib import Path
import shutil
import sys
import uuid

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/'tools/benchmark-harness'))
from otel_phases import sample
from run import digest


def measured(cli, host, library, backend, case, resident):
    def configure(rt):
        plugins = rt.root/'plugins'
        plugins.mkdir()
        rt.env['NORTE_CODE_PLUGINS'] = str(plugins)
        if resident:
            shutil.copyfile(library, plugins/('public-bookmark'+library.suffix))

    def verify(rt):
        data=rt.api('commands',dict(id=str(uuid.uuid4()),version='1.0',type='norte_code.command',
                                    timestamp=0,session_id='',payload=dict(request_id=1,kind=dict(type='list_plugins'))))
        rows, = [f['payload']['plugins'] for f in data['events'] if f.get('payload',{}).get('event')=='plugin_list']
        if resident:
            row, = rows
            if not (row['name']=='public-bookmark' and row['enabled'] and row['loaded'] and not row.get('load_error')
                    and any(c['name']=='public-bookmark' for c in row.get('commands',[]))):
                raise ValueError('expected a resident plugin with the known contribution')
        elif rows:
            raise ValueError('baseline enumerated a plugin')

    return sample(cli,host,backend,case,configure=configure,verify=verify)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    for flag in ['binary','host','fixture']:p.add_argument('--'+flag,type=Path,required=True)
    p.add_argument('--backend',choices=['memory','jsonl','sqlite'],required=True)
    p.add_argument('--iterations',type=int,choices=range(1,31),default=2)
    args=p.parse_args()
    paths=[f.resolve(strict=True) for f in (args.binary,args.host,args.fixture)]
    print(json.dumps(dict(cli_sha256=digest(paths[0]),host_sha256=digest(paths[1]),fixture_sha256=digest(paths[2]),
                          runner_sha256=digest(Path(__file__)),otel_runner_sha256=digest(ROOT/'tools/benchmark-harness/otel_phases.py'),
                          backend=args.backend,scope='resident action plugin; not invoked in these model turns')),flush=True)
    failures=0
    for i in range(args.iterations):
        for case in ['completed','cancel','cli']:
            for resident in ((False,True) if i%2==0 else (True,False)):
                record=dict(case=case,iteration=i,resident=resident)
                try: record.update(measured(*paths,args.backend,case,resident),passed=True)
                except (ValueError, OSError, RuntimeError, StopIteration) as exc:
                    record.update(passed=False,error=type(exc).__name__)
                    failures+=1
                print(json.dumps(record),flush=True)
    return bool(failures)


if __name__=='__main__':raise SystemExit(main())
