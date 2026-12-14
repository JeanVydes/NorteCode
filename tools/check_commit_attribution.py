#!/usr/bin/env python3
"""Fail closed on attribution in automated commit and branch-push workflows."""
import re
from pathlib import Path
import subprocess
import sys

TRAILER = re.compile(rb"(?im)^[ \t]*co-authored-by[ \t]*:")
ARTIFICIAL = frozenset(
    (b"dot", b"codex", b"chatgpt", b"openai", b"claude", b"copilot", b"astra")
)
ZERO = re.compile(r"0{40}|0{64}")


def git(*args):
    return subprocess.check_output(["git", *args], stderr=subprocess.PIPE)


def check_identity(raw):
    match = re.fullmatch(rb"([^<>\n]+) <([^<>\n]+)> [0-9]+ [+-][0-9]{4}", raw)
    if not match:
        raise ValueError("missing or invalid Git author/committer identity")
    name, email = (x.strip().lower() for x in match.groups())
    local = email.split(b"@", 1)[0]
    if name in ARTIFICIAL or local in ARTIFICIAL:
        raise ValueError("prohibited artificial Git author/committer identity")


def check_message(raw):
    if TRAILER.search(raw):
        raise ValueError("Co-authored-by requires human review; do not generate a trailer")


def check_range(head, excluded):
    for oid in git("rev-list", head, "--not", *excluded).decode().splitlines():
        raw = git("cat-file", "commit", oid)
        header, separator, body = raw.partition(b"\n\n")
        try:
            if not separator:
                raise ValueError("invalid Git commit")
            for label in (b"author ", b"committer "):
                matches = [line[len(label):] for line in header.splitlines() if line.startswith(label)]
                if len(matches) != 1:
                    raise ValueError("missing Git attribution header")
                check_identity(matches[0])
            check_message(body)
        except ValueError as error:
            raise ValueError(f"{oid}: {error}") from error


def check_push():
    protected = git(
        "for-each-ref", "--format=%(objectname)", "refs/remotes/origin/main", "refs/remotes/origin/dev"
    ).decode().splitlines()
    for line in sys.stdin:
        _, head, target, previous = line.split()
        if not target.startswith("refs/heads/") or ZERO.fullmatch(head):
            continue
        # Do not re-litigate commits already reachable from protected history.
        # Check the full draft history for forced replacements as well.
        excluded = protected.copy()
        if not protected and not ZERO.fullmatch(previous):
            excluded.append(previous)
        check_range(head, excluded)


def main():
    match sys.argv[1:]:
        case ["identities"]:
            for name in ("GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"):
                check_identity(git("var", name).rstrip(b"\n"))
        case ["message", path]:
            check_message(Path(path).read_bytes())
        case ["range", head, base, *further]:
            check_range(head, [base, *further])
        case ["pre-push"]:
            check_push()
        case _:
            raise ValueError("expected identities, message FILE, range HEAD BASE, or pre-push")


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        print(f"Commit attribution blocked: {error}", file=sys.stderr)
        sys.exit(1)
