"""Drive one isolated TUI, returning only a status code, never terminal bytes."""
import errno
import fcntl
import json
import os
import pty
import re
import select
import struct
import subprocess
import sys
import termios
import time
from pathlib import Path

CASE = "session_state::settled_projection::pty::real_prompt_loop"
ENTER, HIDE, LEAVE = b"\x1b[?1049h", b"\x1b[?25l", b"\x1b[?1049l"
LIMIT = 1 << 20


def controlling_tty():
    # This driver is single-threaded. Give /dev/tty to the child, not the caller.
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def rendered(text):
    # Ratatui may move past unchanged blanks rather than writing a space.
    gap = rb"(?: |\x1b\[[0-9;?]*[mH])+"
    return re.compile(gap.join(re.escape(word) for word in text.split()))


def interact(master, prompt, reply, credential, released, follow_up):
    deadline = time.monotonic() + 15
    answer = rendered(reply)
    # Ratatui only writes changed cells. For 'Answer complete', even
    # a letter within a word can be preserved from the previous status.
    # The distinct status prefix and the first answer must both appear.
    rearmed = rendered(b"Answer")
    output = bytearray()
    sent = None
    quit_sent = False
    while len(output) < LIMIT:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            print("fixture PTY timeout:",
                  "submitted", sent is not None, "follow-up pending", bool(follow_up),
                  "answer drawn", sent is not None and bool(answer.search(output, sent)),
                  "ready drawn", bool(rearmed.search(output)), "quit sent", quit_sent,
                  file=sys.stderr)
            return 11 if sent is None else 12 if not released else 13 if not quit_sent else 14
        readers = [master] if released else [master, 0]
        ready, _, _ = select.select(readers, [], [], remaining)
        if 0 in ready:
            if os.read(0, 1) != b"Q":
                return 15
            released = True
        if master in ready:
            try:
                data = os.read(master, 32768)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                data = b""
            if not data:
                if quit_sent and LEAVE in output and credential not in output:
                    return 0
                return 16
            output.extend(data)
        if sent is None:
            start = output.find(ENTER)
            if start >= 0 and HIDE in output[start:]:
                sent = len(output)
                # Repeated Enter must still cause one submission.
                keys = prompt + b"\r\r"
                if os.write(master, keys) != len(keys):
                    return 17
        elif released and not quit_sent and answer.search(output, sent):
            if follow_up:
                # Re-arm is authoritative; a rendered partial reply alone is not.
                if not rearmed.search(output, sent):
                    continue
                prompt, reply = follow_up
                follow_up = None
                answer = rendered(reply)
                sent = len(output)
                keys = prompt + b"\r\r"
                if os.write(master, keys) != len(keys):
                    return 17
                continue
            if os.write(master, b"\x11") != 1:
                return 18
            quit_sent = True
    return 19


def main(binary, prompt, reply, snapshot=None, *extra):
    if snapshot is None:
        config = Path(os.environ["XDG_CONFIG_HOME"]) / "norte-code/cli.json"
        args = [binary, "--ignored", "--exact", CASE, "--nocapture", "--test-threads=1"]
    else:
        config = Path(snapshot)
        args = [binary, "tui", "--local-raep2", snapshot]
    credential = json.loads(config.read_bytes())["service_auth"].encode()
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 110, 0, 0))
        child = subprocess.Popen(
            args,
            stdin=slave, stdout=slave, stderr=slave, preexec_fn=controlling_tty,
        )
    finally:
        os.close(slave)
    try:
        # Only the libtest waits on the Tap control pipe. Both must render the reply.
        follow_up = tuple(item.encode() for item in extra)
        code = interact(master, prompt.encode(), reply.encode(), credential, snapshot is not None, follow_up)
        if code:
            return code
        return 0 if child.wait(timeout=2) == 0 else 20
    finally:
        os.close(master)
        if child.poll() is None:
            child.kill()
            child.wait(timeout=2)


if __name__ == "__main__":
    try:
        status = main(*sys.argv[1:])
    except Exception:
        status = 21
    sys.exit(status)
