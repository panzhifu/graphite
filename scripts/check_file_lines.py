#!/usr/bin/env python3
"""Fail when a Rust source file exceeds the project line limit."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

DEFAULT_LIMIT = 800


def rust_sources(root: Path) -> list[Path]:
    crates = root / "crates"
    if not crates.is_dir():
        return []
    return sorted(
        path
        for path in crates.glob("*/src/**/*.rs")
        if path.is_file()
    )


def line_count(path: Path) -> int:
    return len(path.read_text(encoding="utf-8").splitlines())


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--max", type=int, default=DEFAULT_LIMIT)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    args = parser.parse_args()

    offenders = [
        (path, count)
        for path in rust_sources(args.root)
        if (count := line_count(path)) > args.max
    ]

    if not offenders:
        print(f"file-length check passed: max {args.max} lines")
        return 0

    print(f"file-length check failed: limit is {args.max} lines", file=sys.stderr)
    for path, count in sorted(offenders, key=lambda item: item[1], reverse=True):
        print(f"  {count:5}  {path.relative_to(args.root)}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
