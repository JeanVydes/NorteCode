"""Real signed CLI/daemon, two interactive PTYs, a harmless workspace read, and no external credentials."""
import errno
import fcntl
import struct
import termios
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
from public_tool_projection import Viewer

def decide(binary, run, choice, expect, paged=False, viewer=None):
    r,w=os.pipe()
    pid,fd=pty.fork()
    if pid==0:
        fcntl.ioctl(0,termios.TIOCSWINSZ,struct.pack("HHHH",12 if paged else 30,96 if paged else 120,0,0))
        os.close(r)
        os.dup2(w,1)
        os.close(w)
        os.chdir(run.workspace)
        os.execve(binary,[binary,"-p","BENCH_READ","--review-tools",*(["--persists"] if paged else [])],run.env)
    os.close(w)
    tape=b""
    end=time.monotonic()+20
    finished=False
    try:
        sent=False
        pages=0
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
            more=list(re.finditer(rb'Type next for more, or deny ([0-9a-f-]+)',tape))
            if len(more)>pages:
                assert paged
                if viewer is not None and pages==0: viewer.attach()
                # An exact allow on a nonfinal page must leave us in private review.
                os.write(fd,b"allow "+more[-1][1]+b"\n" if pages==0 else b"next\n")
                pages=len(more)
            match=re.search(rb'type exactly: allow ([0-9a-f-]+) OR deny \1',tape)
            if match and not sent:
                assert b'fixture.txt' in tape.replace(b'\r\n',b'') and b'Registered identity' in tape
                if paged: assert b"fixture-path-private-" in tape.replace(b"\r\n",b"")
                if paged: assert pages>=2, f"expected early allow to be refused before explicit next; saw {pages} page prompts"
                os.write(fd,choice.encode()+b" "+match[1]+b"\n")
                sent=True
        if time.monotonic()>=end:raise RuntimeError("interactive terminal review timed out")
        _,status=os.waitpid(pid,0)
        finished=True
        if status!=0 or not sent: raise RuntimeError("private review did not complete; transcript withheld")
        stdout=os.read(r,4096).decode().strip()
        assert stdout==expect,(choice,stdout)
        if viewer is not None: viewer.verify()
        if paged:
            # The provider's own tool call is genuine session history. The private review
            # request/answer is not: its fresh sentinel ID must not appear in SQLite/WAL.
            assert not any(match[1] in p.read_bytes() for p in (run.root/"store").rglob("*") if p.is_file())
        assert "fixture-path-private-" not in stdout and "fixture.txt" not in stdout and b'x-norte-approval-controller' not in tape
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
            replay.read_path="/".join(["fixture-path-private-"+"x"*99]*6+["fixture.txt"])
            target=run.workspace/replay.read_path
            target.parent.mkdir(parents=True)
            target.write_text(marker+"\n")
            viewer=Viewer(run)
            decide(binary,run,"allow",marker,paged=True,viewer=viewer)
            run.stop()
            run.start()
            viewer.reopen(run)
            print("PASS: observer live/replay and restarted SQLite legacy/v2 history kept tool identities without arguments; private multi-page arguments inspected; premature allow ignored; signed controller only; noninteractive Ask fails closed; denied read never observed; exactly approved file read observed; no private args on stdout.")
        finally:
            run.stop()
            replay.shutdown()
if __name__=="__main__":main()
