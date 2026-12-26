#!/usr/bin/env python3
"""Check the bundled tracker and filter lists of `aegis-privacy`.

Rules must be well formed, sorted within their group, and not covered by another
rule. Filter rules are validated against the subset the Rust parser accepts:
unimplemented options or pattern syntax are problems here, not surprises at
runtime. With `--dns`, also report tracker domains that no longer exist; that
needs network access, so it is not part of CI.
"""

from __future__ import annotations

import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

LIST = Path(__file__).parent.parent / "crates/aegis-privacy/src/trackers.txt"
FILTERS = Path(__file__).parent.parent / "crates/aegis-privacy/src/filters.txt"
RULE = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z][a-z0-9-]*(?:/[!-~]*)?")
FILTER_HOST = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z][a-z0-9-]*")
# Path characters the Rust parser rejects instead of matching literally.
FILTER_BAD_PATH = set("*?#|[]\\(){}")
FILTER_OPTIONS = {
    "third-party",
    "important",
    "script",
    "stylesheet",
    "image",
    "media",
    "font",
    "xmlhttprequest",
    "fetch",
    "document",
    "subdocument",
    "other",
}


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


def check_filters(text: str) -> list[str]:
    """Validate the bundled filter list the way `FilterList::parse` would."""
    problems = []
    rules: set[str] = set()
    hosts: set[str] = set()
    previous = ""
    for number, line in enumerate(text.splitlines(), 1):
        if not line:
            previous = ""
            continue
        if "##" in line or "#@#" in line:
            problems.append(f"line {number}: cosmetic rules are not applied: {line!r}")
            continue
        if line.startswith("#"):
            previous = ""
            continue
        if line in rules:
            problems.append(f"line {number}: {line} appears twice")
        if line < previous:
            problems.append(f"line {number}: {line} belongs before {previous}")
        rules.add(line)
        previous = line
        body = line[2:] if line.startswith("@@") else line
        pattern, separator, options = body.partition("$")
        anchored = pattern.startswith("||")
        rest = pattern[2:] if anchored else pattern
        host, slash, path_tail = rest.partition("/")
        if host.endswith("^"):
            host = host[:-1]
        if host and not FILTER_HOST.fullmatch(host):
            problems.append(f"line {number}: not a host pattern: {pattern!r}")
        elif not host and not rest.startswith("/"):
            problems.append(f"line {number}: empty host in pattern: {pattern!r}")
        elif not anchored and not rest.startswith("/") and "." not in host:
            problems.append(f"line {number}: not a host pattern: {pattern!r}")
        if host:
            if host in hosts:
                problems.append(f"line {number}: host {host} appears twice")
            hosts.add(host)
        path = "/" + path_tail if slash else ""
        if path != "/*" and any(char in FILTER_BAD_PATH for char in path):
            problems.append(f"line {number}: unsupported path syntax: {path!r}")
        if path.startswith("/^") and len(path) > 2:
            problems.append(f"line {number}: unsupported path syntax: {path!r}")
        if separator:
            for option in options.split(","):
                name = option[1:] if option.startswith("~") else option
                if name.startswith("domain="):
                    entries = name[len("domain=") :].split("|")
                    if any(not entry.lstrip("~") for entry in entries):
                        problems.append(f"line {number}: empty domain option: {option!r}")
                elif name not in FILTER_OPTIONS:
                    problems.append(f"line {number}: unsupported option {option!r}")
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
    problems = check(text) + check_filters(FILTERS.read_text(encoding="utf-8"))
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
