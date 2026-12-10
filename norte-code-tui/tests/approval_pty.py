"""Physical PTY, authenticated localhost daemon and harmless file read; no external provider."""
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import struct
import sys
import tempfile
import termios
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/benchmark-harness"))
from replay import Replay
from runtime import Runtime, save


def exercise(binary, run, allow, expected):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(run.workspace)
        os.execve(binary, [binary, "tui"], run.env)
    tape = b""

    def wait_for(needle, timeout=10):
        nonlocal tape
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if select.select([fd], [], [], .10)[0]:
                tape += os.read(fd, 65536)
            if needle in re.sub(rb'\x1b\[[0-9;?]*[A-Za-z]', b'', tape):
                return
        raise AssertionError(f"missing expected private PTY fixture state {needle!r}; transcript withheld")

    try:
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 35, 110, 0, 0))
        wait_for(b"ready", 6)
        time.sleep(.6)
        os.write(fd, b"BENCH_READ\r")
        wait_for(b"PRIVATE TOOL REVIEW")
        wait_for(b"fixture.txt")
        wait_for(b"identity:")
        if allow:
            os.write(fd, b"\x1b[19~")  # F8 previews Allow, never authorizes.
            wait_for(b"confirm allow")
            os.write(fd, b"\x1b[21~")  # F10 explicitly confirms.
        else:
            os.write(fd, b"\x1b[20~")  # F9 declines.
        wait_for(expected.encode())
        assert b"x-norte-approval-controller" not in tape
    finally:
        os.kill(pid, signal.SIGTERM)
        os.waitpid(pid, 0)
        os.close(fd)


def main():
    binary = str(Path(sys.argv[1]).resolve(strict=True))
    marker = "fixture-value-023c"
    with tempfile.TemporaryDirectory() as d, Replay() as replay:
        run = Runtime(binary, Path(d), "sqlite", replay, "fixture.txt", marker)
        run.env["NORTE_CODE_AUTH_TOKEN"] = "local-test-only"
        service = run.config / "service.json"
        cfg = json.loads(service.read_text())
        cfg["agents"][0]["approvals"] = {"ask": ["read"]}
        save(service, cfg)
        try:
            run.start()
            client = run.config / "cli.json"
            save(client, dict(json.loads(client.read_text()), service_auth="local-test-only",
                              interactive_tool_review=True))
            exercise(binary, run, False, "fixture-not-observed")
            exercise(binary, run, True, marker)
            print("PASS: actual controller TUI showed exact harmless arguments; F9 denied and F8/F10 allowed one read.")
        finally:
            run.stop()
            replay.shutdown()


if __name__ == "__main__":
    main()
