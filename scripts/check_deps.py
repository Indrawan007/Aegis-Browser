#!/usr/bin/env python3
"""Enforce Aegis crate dependency boundaries and acyclicity.

Uses `cargo metadata --no-deps` so only workspace members are inspected. Every
Aegis crate dependency must appear in the allowlist below; external crates are
not policed here (cargo-deny handles licenses/advisories).
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from collections import defaultdict

ALLOWED_AEGIS_DEPENDENCIES = {
    "aegis-browser": {"aegis-core", "aegis-network", "aegis-privacy", "aegis-storage"},
    "aegis-core": set(),
    "aegis-ipc": {"aegis-core"},
    "aegis-security": {"aegis-core"},
    # Wires the whole engine together in two processes.
    "aegis-page": {
        "aegis-browser",
        "aegis-compositor",
        "aegis-core",
        "aegis-css",
        "aegis-dom",
        "aegis-html",
        "aegis-ipc",
        "aegis-layout",
        "aegis-network",
        "aegis-privacy",
        "aegis-renderer",
        "aegis-security",
        "aegis-storage",
        "aegis-style",
        "aegis-webapi",
    },
    # Applications.
    "aegis-desktop": {"aegis-core", "aegis-page", "aegis-text"},
    "aegis-snapshot": {"aegis-compositor", "aegis-core", "aegis-page"},
    "aegis-storage": {"aegis-core"},
    "aegis-dom": {"aegis-core"},
    "aegis-html": {"aegis-core", "aegis-dom"},
    "aegis-css": set(),
    "aegis-style": {"aegis-css", "aegis-dom"},
    "aegis-layout": {"aegis-core", "aegis-dom", "aegis-style"},
    "aegis-text": set(),
    "aegis-compositor": {"aegis-core", "aegis-text"},
    "aegis-renderer": {
        "aegis-compositor",
        "aegis-core",
        "aegis-css",
        "aegis-dom",
        "aegis-html",
        "aegis-layout",
        "aegis-style",
        "aegis-text",
    },
    "aegis-js": set(),
    "aegis-webapi": {
        "aegis-core",
        "aegis-css",
        "aegis-dom",
        "aegis-html",
        "aegis-ipc",
        "aegis-js",
        "aegis-style",
    },
    "aegis-network": {"aegis-core", "aegis-ipc"},
    "aegis-privacy": {"aegis-core"},
}

# Test-only dependencies (cargo metadata kind == "dev"). They still must be
# known workspace crates and acyclic, but normal crate boundaries stay strict.
ALLOWED_AEGIS_DEV_DEPENDENCIES = {
    "aegis-style": {"aegis-html"},
    "aegis-layout": {"aegis-html"},
}


def load_metadata() -> dict:
    env = dict(os.environ)
    env.setdefault("RUSTUP_TOOLCHAIN", "stable")
    output = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        env=env,
    )
    return json.loads(output)


def main() -> int:
    metadata = load_metadata()
    packages = metadata.get("packages", [])
    workspace_names = {package["name"] for package in packages}
    errors: list[str] = []

    for name in sorted(workspace_names - set(ALLOWED_AEGIS_DEPENDENCIES)):
        errors.append(f"workspace crate `{name}` is not listed in scripts/check_deps.py")

    graph: dict[str, set[str]] = defaultdict(set)
    dev_graph: dict[str, set[str]] = defaultdict(set)
    for package in sorted(packages, key=lambda item: item["name"]):
        name = package["name"]
        if name not in ALLOWED_AEGIS_DEPENDENCIES:
            continue
        allowed = ALLOWED_AEGIS_DEPENDENCIES[name]
        allowed_dev = ALLOWED_AEGIS_DEV_DEPENDENCIES.get(name, set())
        for dependency in package.get("dependencies", []):
            dep_name = dependency["name"]
            if not dep_name.startswith("aegis-"):
                continue
            is_dev = dependency.get("kind") == "dev"
            if dep_name == name:
                errors.append(f"crate `{name}` depends on itself")
                continue
            if dep_name not in workspace_names:
                errors.append(
                    f"crate `{name}` depends on unknown Aegis crate `{dep_name}`"
                )
                continue
            if is_dev:
                dev_graph[name].add(dep_name)
                if dep_name not in allowed_dev:
                    errors.append(
                        f"crate `{name}` is not allowed to dev-depend on `{dep_name}` "
                        f"(allowed dev Aegis deps: {sorted(allowed_dev) or 'none'})"
                    )
                continue
            graph[name].add(dep_name)
            if dep_name not in allowed:
                errors.append(
                    f"crate `{name}` is not allowed to depend on `{dep_name}` "
                    f"(allowed Aegis deps: {sorted(allowed) or 'none'})"
                )

    # Cycle detection over workspace Aegis crates, including test-only edges.
    combined: dict[str, set[str]] = defaultdict(set)
    for source, targets in graph.items():
        combined[source].update(targets)
    for source, targets in dev_graph.items():
        combined[source].update(targets)

    state: dict[str, int] = {}
    stack: list[str] = []

    def visit(node: str) -> None:
        state[node] = 1
        stack.append(node)
        for neighbour in sorted(combined.get(node, ())):
            if state.get(neighbour, 0) == 0:
                visit(neighbour)
            elif state.get(neighbour) == 1:
                cycle_start = stack.index(neighbour)
                cycle = " -> ".join(stack[cycle_start:] + [neighbour])
                errors.append(f"Aegis dependency cycle: {cycle}")
        stack.pop()
        state[node] = 2

    for node in sorted(workspace_names & set(ALLOWED_AEGIS_DEPENDENCIES)):
        if state.get(node, 0) == 0:
            visit(node)

    if errors:
        print("Dependency policy check failed:", file=sys.stderr)
        for error in errors:
            print(f"  - {error}", file=sys.stderr)
        return 1

    print("Dependency policy OK:")
    for name in sorted(workspace_names & set(ALLOWED_AEGIS_DEPENDENCIES)):
        deps = sorted(graph.get(name, ()))
        dev_deps = sorted(dev_graph.get(name, ()))
        line = f"  {name} -> {', '.join(deps) if deps else '(no Aegis deps)'}"
        if dev_deps:
            line += f" [dev: {', '.join(dev_deps)}]"
        print(line)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
