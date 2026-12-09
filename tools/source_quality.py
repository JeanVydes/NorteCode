#!/usr/bin/env python3
"""Reject growth of oversized Rust source files and new exact copy/paste blocks.

Compare with the revision being integrated, not a permanent exemption list.
Use --full to inventory all debt; the default HEAD checks a local working tree.
Clone detection compares at least 16 substantive lines, ignoring indentation,
comments and punctuation-only lines; it does not detect renamed-symbol clones.
"""

import argparse
from collections import Counter, defaultdict
import hashlib
from io import BytesIO
from pathlib import Path
import subprocess
import sys
import tomllib

from architecture_check import ROOT, members

MAX_LINES = 300
CLONE_LINES = 16


def git(*args, stdin=None):
    return subprocess.check_output(["git", *args], cwd=ROOT, input=stdin)


def previous_dirs(rev):
    """Use the base manifest, not today's crate names, for the old budget."""
    workspace = tomllib.loads(git("show", f"{rev}:Cargo.toml").decode())["workspace"]
    # Resolve member globs against files in the base revision, including crates
    # that no longer have a working-tree directory. Apply workspace exclusions.
    manifests = git("ls-tree", "-rz", "--name-only", rev).decode().split("\0")
    roots = (Path(path).parent for path in manifests if Path(path).name == "Cargo.toml")
    return sorted(str(root / "src") for root in roots
                  if any((Path("/") / root).match("/" + pattern) for pattern in workspace["members"])
                  and not any((Path("/") / root).match("/" + pattern) for pattern in workspace.get("exclude", [])))


def old_sources(rev, dirs):
    entries = git("ls-tree", "-rz", rev, "--", *dirs).split(b"\0")
    names, objects = [], []
    for entry in entries:
        if not entry.endswith(b".rs"):
            continue
        attrs, filename = entry.split(b"\t", 1)
        mode, kind, sha = attrs.split()
        if kind == b"blob" and mode.startswith(b"100"):
            names.append(filename.decode())
            objects.append(sha)
    out = BytesIO(git("cat-file", "--batch", stdin=b"".join(sha + b"\n" for sha in objects)))
    for name in names:
        size = int(out.readline().split()[2])
        yield name, out.read(size).decode("utf-8")
        out.read(1)


def renames(rev, dirs):
    """Keep the old budget when Git recognizes a moved source file."""
    fields = iter(git("diff", "--find-renames", "--name-status", "-z", rev, "--", *dirs).split(b"\0"))
    moved = {}
    for status in fields:
        if not status:
            continue
        old = next(fields).decode()
        if status.startswith(b"R"):
            moved[next(fields).decode()] = old
    return moved


def metrics(sources):
    sizes, counts, samples = {}, Counter(), defaultdict(list)
    for name, text in sources:
        lines = text.splitlines()
        sizes[name] = len(lines)
        code = [(i, s) for i, line in enumerate(lines, 1) if (s := line.strip())
                and not s.startswith("//") and any(ch.isalnum() for ch in s)]
        for idx in range(len(code) - CLONE_LINES + 1):
            span = code[idx:idx + CLONE_LINES]
            snippet = "\n".join(s for _, s in span)
            key = hashlib.blake2b(snippet.encode(), digest_size=16).digest()
            counts[key] += 1
            if len(samples[key]) < 3:
                samples[key].append((name, span[0][0]))
    return sizes, counts, samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--base", default="HEAD")
    mode.add_argument("--full", action="store_true")
    args = parser.parse_args()
    dirs = sorted(str(Path(p["manifest_path"]).parent.relative_to(ROOT) / "src") for p in members().values())
    old_dirs = [] if args.full else previous_dirs(args.base)
    previous, old_counts, _ = metrics([] if args.full else old_sources(args.base, old_dirs))
    paths = sorted(path for d in dirs for path in (ROOT / d).rglob("*.rs") if not path.is_symlink())
    sizes, counts, samples = metrics((str(p.relative_to(ROOT)), p.read_text()) for p in paths)
    moved = {} if args.full else renames(args.base, sorted(set(dirs) | set(old_dirs)))
    problems = []
    for path, size in sizes.items():
        limit = max(MAX_LINES, previous.get(moved.get(path, path), 0))
        if size > limit:
            problems.append(f"{path}: {size} lines (limit {limit})")
    clones = [k for k, n in counts.items() if n > max(old_counts[k], 1)]
    if clones:
        problems.append(f"{len(clones)} new or expanded duplicate windows of {CLONE_LINES} code lines; examples:")
        shown = []
        for key in clones:
            sample = samples[key]
            if any(all(a == b and abs(i-j) < CLONE_LINES for (a, i), (b, j) in zip(sample, prev))
                   for prev in shown):
                continue
            problems.append("  " + " and ".join(f"{path}:{i}" for path, i in sample))
            shown.append(sample)
            if len(shown) == 12:
                break
    if problems:
        sys.exit("\n".join(problems))
    print(f"Checked {len(paths)} Rust source files; no file-size or duplicate-block regressions.")


if __name__ == "__main__":
    main()
