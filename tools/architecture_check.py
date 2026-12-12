#!/usr/bin/env python3
"""Check workspace dependency direction using Cargo's resolved declarations.

Path-based member identity covers aliases, inherited dependencies and every
target/feature declaration, even when a target isn't installed here. Dev-only
edges are test fixtures, not production dependencies.
"""

import json
from pathlib import Path
import subprocess
import sys
from urllib.parse import parse_qs, urlsplit

ROOT = Path(__file__).resolve().parent.parent


def members():
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT
    ))
    return {p["name"]: p for p in metadata["packages"] if p["id"] in metadata["workspace_members"]}


def violations(packages):
    dirs = {Path(p["manifest_path"]).parent.resolve(): name for name, p in packages.items()}
    for package in packages.values():
        for dep in package["dependencies"]:
            source = dep.get("source") or ""
            if source.startswith("registry+") and dep["req"] == "*":
                yield f'{package["name"]}: unbounded registry dependency {dep["name"]}'
            if source.startswith("git+") and "rev" not in parse_qs(urlsplit(source).query):
                yield f'{package["name"]}: Git dependency {dep["name"]} has no pinned revision'
    edges = {
        name: {dirs[Path(d["path"]).resolve()] for d in p["dependencies"]
               if d.get("kind") != "dev" and d.get("path") and Path(d["path"]).resolve() in dirs}
        for name, p in packages.items()
    }
    # Protocol/SDK client, configuration and persistence contracts have no
    # dependency on the running host. Stores implement contracts, never peers.
    wire, core = "norte-code-wire", "norte-code-core"
    allowed = {
        wire: set(), core: {wire}, "norte-code-config": {wire},
        "norte-code-client": {wire}, "norte-code-plugin-host": {wire, "norte-code-plugin-api"},
        "norte-code-plugin-api": {wire}, "norte-code-prompts": {wire},
        **{name: {wire, core} for name in edges if name.startswith("norte-code-store-")},
    }
    # An application policy is independently replaceable. Its only production
    # workspace contracts are the public plugin API and wire shapes. A distribution
    # can choose applications; the execution engine may not depend on that choice.
    applications = {
        name for name, package in packages.items()
        if Path(package["manifest_path"]).resolve().is_relative_to(ROOT / "extensions")
    }
    for name in applications:
        allowed[name] = {wire, "norte-code-plugin-api"}
    for name in edges:
        if name in applications or name == "norte-code-cli":
            continue
        for app in sorted(edges[name] & applications):
            yield f"foundation depends on an application extension: {name} -> {app}"
    for origin, permitted in allowed.items():
        if origin not in edges:
            yield f"missing expected architectural boundary: {origin}"
            continue
        todo = [(origin, [origin])]
        seen = {origin}
        while todo:
            node, path = todo.pop()
            for dep in sorted(edges[node] - seen):
                seen.add(dep)
                if dep not in permitted:
                    yield "forbidden production dependency: " + " -> ".join(path + [dep])
                todo.append((dep, path + [dep]))
    runtime = edges.get("norte-code-agent", set())
    for forbidden in sorted(runtime & {"norte-code-raep", "norte-code-cli", "norte-code-tui",
                                       "norte-code-store-sqlite", "norte-code-store-jsonl"}):
        yield f"execution depends on a frontend or durable backend: norte-code-agent -> {forbidden}"


if __name__ == "__main__":
    errors = list(violations(members()))
    if errors:
        sys.exit("\n".join(errors))
    print("Workspace dependency boundaries OK.")
