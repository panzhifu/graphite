#!/usr/bin/env python3
"""Fail when a Rust source file exceeds the project line limit."""

from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path

DEFAULT_LIMIT = 800


def rust_sources(root: Path) -> list[Path]:
    sources = []
    for directory in ("crates", "apps"):
        base = root / directory
        for current, children, names in os.walk(base):
            children[:] = [child for child in children if child != "target"]
            folder = Path(current)
            sources.extend(folder / name for name in names if name.endswith(".rs"))
    return sorted(sources)


def line_count(path: Path) -> int:
    return len(path.read_text(encoding="utf-8").splitlines())


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--max", type=int, default=DEFAULT_LIMIT)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    args = parser.parse_args()

    sources = rust_sources(args.root)
    if not sources:
        print(f"no Rust sources found under {args.root}/crates or apps", file=sys.stderr)
        return 1

    offenders = [
        (path, count)
        for path in sources
        if (count := line_count(path)) > args.max
    ]

    if not offenders:
        print(f"file-length check passed: {len(sources)} files, max {args.max} lines")
        return 0

    print(f"file-length check failed: limit is {args.max} lines", file=sys.stderr)
    for path, count in sorted(offenders, key=lambda item: item[1], reverse=True):
        print(f"  {count:5}  {path.relative_to(args.root)}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
