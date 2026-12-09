#!/usr/bin/env python3
"""Fail when the declared Rust MSRV drifts from CI or the documentation.

The workspace ``rust-version`` is the single source of truth. The CI ``test``
matrix must build and test on exactly that version, and each document that
states a minimum Rust version must state the same one.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# file -> pattern whose group 1 is the version the file claims.
DOC_CLAIMS = {
    "README.md": r"\*\*Requirements\*\*: Rust (\d+\.\d+)\+",
    "CONTRIBUTING.md": r"- Rust (\d+\.\d+) or later",
    "llms.txt": r"Minimum Rust version: (\d+\.\d+)",
    "docs/PRD.md": r"\| Rust \| >= (\d+\.\d+) \|",
}


def declared() -> str:
    m = re.search(r'^rust-version\s*=\s*"(\d+\.\d+)"', (ROOT / "Cargo.toml").read_text(), re.M)
    if not m:
        sys.exit("Cargo.toml has no workspace rust-version")
    return m.group(1)


def main() -> int:
    msrv = declared()
    problems = []
    ci = (ROOT / ".github/workflows/ci.yml").read_text()
    m = re.search(r"^\s*rust:\s*\[([^\]]*)\]", ci, re.M)
    versions = re.findall(r"\d+\.\d+", m.group(1)) if m else []
    if msrv not in versions:
        problems.append(f"CI test matrix {versions} does not include the declared MSRV {msrv}")
    for path, pattern in DOC_CLAIMS.items():
        found = re.search(pattern, (ROOT / path).read_text())
        if not found:
            problems.append(f"{path}: no MSRV statement matched {pattern!r}")
        elif found.group(1) != msrv:
            problems.append(f"{path}: states Rust {found.group(1)}, manifest declares {msrv}")
    for problem in problems:
        print(f"::error::{problem}")
    print(f"declared MSRV {msrv}: {'OK' if not problems else 'MISMATCH'}")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
