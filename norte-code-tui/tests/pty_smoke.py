"""Exercise the actual terminal, without a service, credentials or providers.

Usage: python3 norte-code-tui/tests/pty_smoke.py /absolute/path/to/norte-code-tui
       python3 norte-code-tui/tests/pty_smoke.py /absolute/path/to/norte tui
"""
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import signal
import socket
import struct
import sys
import tempfile
import termios
import time


def exercise(argv):
    exe = str(Path(argv[0]).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix="norte-tui-pty-") as temp, socket.socket() as unused:
        # Bound, not listening: requests fail immediately without hitting any
        # actual service. Keep owning the port until this run exits.
        unused.bind(("127.0.0.1", 0))
        home = Path(temp)
        config = home / ".config" / "norte-code"
        config.mkdir(parents=True)
        (config / "cli.json").write_text(json.dumps({
            "service_type": "remote",
            "service_url": f"http://127.0.0.1:{unused.getsockname()[1]}",
        }))
        env = dict(HOME=temp, XDG_CONFIG_HOME=str(home / ".config"),
                   XDG_DATA_HOME=str(home / "data"), XDG_STATE_HOME=str(home / "state"),
                   XDG_RUNTIME_DIR=temp, TERM="xterm-256color", LANG="C.UTF-8",
                   PATH="/usr/bin:/bin", NO_PROXY="127.0.0.1")
        child, fd = pty.fork()
        if child == 0:
            os.chdir(temp)
            os.execve(exe, [exe, *argv[1:]], env)

        def resize(columns, rows):
            fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
            os.kill(child, signal.SIGWINCH)

        def read_for(seconds):
            stop = time.monotonic() + seconds
            out = bytearray()
            while time.monotonic() < stop:
                ready, _, _ = select.select([fd], [], [], max(0, stop - time.monotonic()))
                if ready:
                    try:
                        data = os.read(fd, 65536)
                    except OSError:
                        break
                    if not data:
                        break
                    out.extend(data)
            return bytes(out)

        try:
            resize(96, 28)
            boot = read_for(2.5)
            assert b"\x1b[?1049h" in boot, "application did not enter alternate screen"
            # Type, but never submit a prompt. The editor must paint a change.
            os.write(fd, b"typed-offline")
            typed = read_for(.7)
            assert typed, "physical keyboard input caused no terminal update"
            # Alt+4 goes to a nonanimated page; an idle model should go quiet.
            os.write(fd, b"\x1b4")
            read_for(.9)
            # Narrow split, return to a normal full-size window.
            for cols, rows in [(40, 12), (20, 8), (96, 28)]:
                resize(cols, rows)
                assert read_for(.5), f"resize to {cols}x{rows} caused no terminal update"
            read_for(.8)
            # A finite transition (including a reconnect notice) may end during
            # the first sample. Require two consecutive quiet intervals, and
            # report the settling samples rather than discarding them silently.
            idle_samples = []
            for _ in range(8):
                idle_samples.append(len(read_for(.8)))
                if idle_samples[-2:] == [0, 0]:
                    break
            assert idle_samples[-2:] == [0, 0], f"terminal never settled: {idle_samples}"
            os.write(fd, b"\x11")
            end = read_for(1.2)
            # The PTY can close just before the process becomes waitable.
            deadline = time.monotonic() + 2
            while True:
                exited, status = os.waitpid(child, os.WNOHANG)
                if exited == child:
                    child = None
                    break
                assert time.monotonic() < deadline, "Ctrl+Q did not exit in time"
                time.sleep(.02)
            assert os.waitstatus_to_exitcode(status) == 0, f"Ctrl+Q exit status: {status}"
            assert b"\x1b[?1049l" in end, "alternate screen was not restored"
            print(json.dumps(dict(startup_bytes=len(boot), typing_bytes=len(typed),
                                  resize=["40x12","20x8","96x28"], quiet_interval_ms=800,
                                  idle_terminal_bytes=idle_samples[-1], settling_samples=idle_samples, exit=0)))
        finally:
            if child:
                try:
                    os.kill(child, signal.SIGTERM)
                    os.waitpid(child, 0)
                except ProcessLookupError:
                    pass
            os.close(fd)


if __name__ == "__main__":
    exercise(sys.argv[1:])
