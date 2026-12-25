#!/usr/bin/env python3
"""Check normal dependency boundaries in each package's own feature graph."""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

PRODUCTS = {"pg-app", "graphite-mindmap", "graphite-company"}
CANVAS = {"pg-model", "pg-interaction", "pg-canvas-ui"}
CORE = "pg-agent-core"
HOST = "pg-agent-canvas-host"
TOOLS = "pg-tool-api"
REQUIRED = CANVAS | {CORE, HOST, TOOLS, "pg-workflow"}
AGENT_TOOLS = ("pg-agent-", "pg-tool-")


def cargo(root: Path, command: str, *args: str) -> str:
    cmd = ["cargo", command, "--locked", "--offline", "--color", "never", *args]
    result = subprocess.run(cmd, cwd=root, capture_output=True, encoding="utf-8")
    if result.returncode:
        raise ValueError(f"{' '.join(cmd)} failed\n{result.stderr.strip()}")
    return result.stdout


def tree(root: Path, package: str, *flags: str) -> dict[str, set[str]]:
    output = cargo(
        root, "tree", "-p", package, "--edges", "normal", "--prefix", "none",
        "--format", "{p}|{f}", *flags,
    )
    graph: dict[str, set[str]] = {}
    for line in output.splitlines():
        label, features = line.removesuffix(" (*)").rsplit("|", 1)
        name = label.split(" ", 1)[0]
        graph.setdefault(name, set()).update(filter(None, features.split(",")))
    if next(iter(graph), None) != package:
        raise ValueError(f"missing root in cargo tree for {package}")
    return graph


def violations(package: str, graph: dict[str, set[str]], apps: set[str]) -> set[str]:
    deps = graph.keys() - {package}
    if package in PRODUCTS:
        return deps & PRODUCTS
    bad = deps & (apps | PRODUCTS)
    if package in CANVAS:
        bad.update(name for name in deps if name.startswith(AGENT_TOOLS))
    if package in {CORE, HOST, TOOLS}:
        bad.update(name for name in deps if name == "gpui" or name.startswith(("gpui-", "gpui_")))
    if package in {CORE, TOOLS}:
        bad.update(deps & CANVAS)
        bad.update(name for name in deps if name.startswith("pg-agent-"))
    if package == CORE:
        bad.update(name for name in deps if name.startswith("pg-tool-") and name != TOOLS)
        if "runtime" in graph.get(TOOLS, set()):
            bad.add(f"{TOOLS}/runtime")
    return bad


def check_editor(root: Path, product: str, features: dict) -> list[str]:
    errors = []
    for flags in [(), ("--features", "workflow")]:
        if flags and "workflow" not in features:
            errors.append(f"missing feature: {product}/workflow")
            continue
        graph = tree(root, product, "--no-default-features", *flags)
        label = " ".join([product, "--no-default-features", *flags])
        bad = sorted(name for name in graph if name.startswith(AGENT_TOOLS))
        if bad:
            errors.append(f"{label} reaches {', '.join(bad)}")
        if flags and "pg-workflow" not in graph:
            errors.append(f"{label} does not include pg-workflow")
    return errors


def check(root: Path) -> list[str]:
    metadata = json.loads(cargo(root, "metadata", "--no-deps", "--format-version", "1"))
    if Path(metadata["workspace_root"]) != root:
        raise ValueError(f"not a workspace root: {root}")
    packages = {p["name"]: p for p in metadata["packages"]}
    paths = {name: Path(p["manifest_path"]) for name, p in packages.items()}
    crates = {name for name, path in paths.items() if path.is_relative_to(root / "crates")}
    apps = {name for name, path in paths.items() if path.is_relative_to(root / "apps")}
    products = apps & PRODUCTS
    errors = [f"missing crate: {name}" for name in sorted(REQUIRED - crates)]
    if not products:
        errors.append(f"missing product under apps: expected one of {sorted(PRODUCTS)}")
    if TOOLS in crates and "runtime" not in packages[TOOLS]["features"]:
        errors.append(f"missing feature: {TOOLS}/runtime")
    for package in sorted(crates | products):
        graph = tree(root, package, "--all-features")
        bad = violations(package, graph, apps)
        if bad:
            errors.append(f"{package} --all-features reaches {', '.join(sorted(bad))}")
    for product in sorted(products):
        errors.extend(check_editor(root, product, packages[product]["features"]))
    print(f"checked {len(crates)} crates and products: {', '.join(sorted(products))}")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    try:
        errors = check(args.root.resolve())
    except (OSError, ValueError) as exc:
        errors = [str(exc)]
    for error in errors:
        print(f"architecture check failed: {error}", file=sys.stderr)
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
