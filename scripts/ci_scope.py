#!/usr/bin/env python3
"""Decide whether a pull request changes documentation only.

Prints ``docs_only=true`` or ``docs_only=false`` for ``git diff BASE HEAD``.
It fails closed: any path that is not on the documentation allowlist, a
rename or deletion touching a non-documentation path, an empty diff or a git
error all produce ``false`` so the full validation runs.

Policy and automation files (AGENTS.md, CONTRIBUTING.md, SECURITY.md, the
CHANGELOG, anything under .github/, crate READMEs and every source or
manifest file) are deliberately not documentation here.
"""
from __future__ import annotations

import subprocess
import sys

DOC_ROOT_FILES = {"README.md", "ROADMAP.md"}
DOC_SUFFIXES = (".md", ".png", ".jpg", ".jpeg", ".svg", ".webp")


def is_doc_path(path: str) -> bool:
    if path in DOC_ROOT_FILES:
        return True
    return path.startswith("docs/") and path.endswith(DOC_SUFFIXES) and ".." not in path.split("/")


def docs_only(paths: list[str]) -> bool:
    return bool(paths) and all(is_doc_path(p) for p in paths)


def changed_paths(base: str, head: str) -> list[str]:
    # --no-renames reports a rename as a delete plus an add, so both the old
    # and the new path are classified.
    out = subprocess.run(
        ["git", "-c", "core.quotePath=false", "diff", "--no-renames", "--name-only", "-z", base, head],
        check=True, capture_output=True,
    ).stdout
    return [p.decode("utf-8", "surrogateescape") for p in out.split(b"\0") if p]


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print("usage: ci_scope.py BASE HEAD", file=sys.stderr)
        return 2
    try:
        result = docs_only(changed_paths(argv[1], argv[2]))
    except (subprocess.CalledProcessError, OSError) as exc:
        print(f"git diff failed, running full validation: {exc}", file=sys.stderr)
        result = False
    print(f"docs_only={'true' if result else 'false'}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
