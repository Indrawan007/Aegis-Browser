#!/usr/bin/env python3
"""Check the bundled tracker list of `aegis-privacy`.

Rules must be well formed, sorted within their group, and not covered by another
rule. With `--dns`, also report domains that no longer exist; that needs network
access, so it is not part of CI.
"""

from __future__ import annotations

import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

LIST = Path(__file__).parent.parent / "crates/aegis-privacy/src/trackers.txt"
RULE = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z][a-z0-9-]*(?:/[!-~]*)?")


def check(text: str) -> list[str]:
    problems = []
    rules: set[str] = set()
    previous = ""
    for number, line in enumerate(text.splitlines(), 1):
        if not line or line.startswith("#"):
            previous = ""
            continue
        if not RULE.fullmatch(line):
            problems.append(f"line {number}: not a rule: {line!r}")
        if line in rules:
            problems.append(f"line {number}: {line} appears twice")
        if line < previous:
            problems.append(f"line {number}: {line} belongs before {previous}")
        rules.add(line)
        previous = line
    for rule in sorted(rules):
        labels = rule.split("/")[0].split(".")
        parents = {".".join(labels[start:]) for start in range(len(labels) - 1)}
        for parent in (parents - {rule}) & rules:
            problems.append(f"{rule} is already covered by {parent}")
    return problems


def is_gone(domain: str) -> bool:
    """Whether no name server is known for the domain or the ones above it."""
    labels = domain.split(".")
    for start in range(len(labels) - 1):
        name = ".".join(labels[start:])
        command = ["dig", "+short", "+time=3", "NS", name]
        if subprocess.run(command, capture_output=True, text=True, check=True).stdout.strip():
            return False
    return True


def main() -> int:
    text = LIST.read_text(encoding="utf-8")
    problems = check(text)
    if "--dns" in sys.argv[1:]:
        domains = sorted(
            {line.split("/")[0] for line in text.splitlines() if line and line[0] != "#"}
        )
        with ThreadPoolExecutor(16) as pool:
            gone = [domain for domain, bad in zip(domains, pool.map(is_gone, domains)) if bad]
        problems += [f"{domain} does not exist" for domain in gone]
    for problem in problems:
        print(problem, file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
