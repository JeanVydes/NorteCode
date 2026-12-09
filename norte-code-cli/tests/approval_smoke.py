"""Real signed CLI/daemon, two interactive PTYs, a harmless workspace read, and no external credentials."""
import errno
import json
import os
import pty
import re
import select
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/benchmark-harness"))
from runtime import Runtime, save
from replay import Replay

def decide(binary, run, choice, expect):
    r,w=os.pipe()
    pid,fd=pty.fork()
    if pid==0:
        os.close(r)
        os.dup2(w,1)
        os.close(w)
        os.chdir(run.workspace)
        os.execve(binary,[binary,"-p","BENCH_READ", "--review-tools"],run.env)
    os.close(w)
    tape=b""
    end=time.monotonic()+20
    finished=False
    try:
        sent=False
        while time.monotonic()<end:
            ready,_,_=select.select([fd],[],[],0.20)
            if ready:
                try:
                    data=os.read(fd,8192)
                except OSError as e:
                    if e.errno != errno.EIO: raise
                    data=b""
                tape+=data
                if not data:break
            match=re.search(rb'type exactly: allow ([0-9a-f-]+) OR deny \1',tape)
            if match and not sent:
                assert b'fixture.txt' in tape and b'Registered identity' in tape
                os.write(fd,choice.encode()+b" "+match[1]+b"\n")
                sent=True
        if time.monotonic()>=end:raise RuntimeError("interactive terminal review timed out")
        _,status=os.waitpid(pid,0)
        finished=True
        if status!=0 or not sent: raise RuntimeError("review did not complete: "+tape.decode(errors="replace")[-750:])
        stdout=os.read(r,4096).decode().strip()
        assert stdout==expect,(choice,stdout)
        assert "fixture.txt" not in stdout and b'x-norte-approval-controller' not in tape
    finally:
        if not finished:
            try:os.kill(pid,signal.SIGKILL)
            except ProcessLookupError:pass
            os.waitpid(pid,0)
        os.close(r);os.close(fd)

def main():
    binary=str(Path(sys.argv[1]).resolve())
    marker="fixture-value-023c"
    with tempfile.TemporaryDirectory() as d, Replay() as replay:
        run=Runtime(binary,Path(d),"sqlite",replay,"fixture.txt",marker)
        run.env["NORTE_CODE_AUTH_TOKEN"]="local-test-only"
        conf=run.config/"service.json"
        cfg=json.loads(conf.read_text())
        cfg["agents"][0]["approvals"]={"ask":["read"]}
        save(conf,cfg)
        try:
            run.start()
            conf=run.config/"cli.json"
            save(conf,dict(json.loads(conf.read_text()),service_auth="local-test-only"))
            # No fake TTY: requesting review from a pipeline is rejected before any provider call.
            plain=subprocess.run([binary,"-p","BENCH_READ","--review-tools"],env=run.env,cwd=run.workspace,stdin=subprocess.DEVNULL,capture_output=True)
            assert plain.returncode!=0 and not replay.calls
            assert run.cli("-p","BENCH_READ")=="fixture-not-observed"
            decide(binary,run,"deny","fixture-not-observed")
            decide(binary,run,"allow",marker)
            print("PASS: signed controller only; noninteractive Ask fails closed; denied read never observed; exactly approved file read observed; no private args on stdout.")
        finally:
            run.stop()
            replay.shutdown()
if __name__=="__main__":main()
