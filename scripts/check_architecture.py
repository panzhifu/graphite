#!/usr/bin/env python3
"""Check normal dependency boundaries in each package's own feature graph."""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

PRODUCTS = {"pg-app": "graphite-editor", "graphite-mindmap": "graphite-mindmap",
            "graphite-company": "graphite-company"}
LIBRARIES = ("graphite-notes", "graphite-mindmap/model", "graphite-company/model")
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


def violations(package: str, graph: dict[str, set[str]], apps: set[str], shared: set[str]) -> set[str]:
    deps = graph.keys() - {package}
    bad = deps & (apps | PRODUCTS.keys())
    if package in apps:
        bad.difference_update(shared)
    if package == "graphite-company":
        bad.discard("pg-employee")
    if package in shared:
        bad.update(name for name in deps if name == "gpui" or name.startswith(("gpui-", "gpui_")))
        bad.update(name for name in deps if name.startswith(AGENT_TOOLS) or name == "pg-workflow")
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


def check_product(root: Path, product: str, features: dict) -> list[str]:
    errors = []
    for feature in ("agent", "workflow"):
        if feature not in features:
            errors.append(f"missing feature: {product}/{feature}")
    for feature in (None, "workflow", "agent"):
        if feature and feature not in features:
            continue
        flags = ["--no-default-features"]
        if feature:
            flags.extend(["--features", feature])
        graph = tree(root, product, *flags)
        label = " ".join([product, *flags])
        if feature != "agent":
            bad = sorted(name for name in graph if name.startswith(AGENT_TOOLS))
            if bad:
                errors.append(f"{label} reaches {', '.join(bad)}")
        elif CORE not in graph:
            errors.append(f"{label} does not include {CORE}")
        if feature == "workflow" and "pg-workflow" not in graph:
            errors.append(f"{label} does not include pg-workflow")
        if feature != "workflow" and "pg-workflow" in graph:
            errors.append(f"{label} reaches pg-workflow")
    return errors


def check_layout(root: Path, packages: dict, paths: dict[str, Path]) -> list[str]:
    errors = []
    binaries: dict[str, str] = {}
    for name, package in packages.items():
        for target in package["targets"]:
            if "bin" not in target["kind"]:
                continue
            binary = target["name"]
            owner = binaries.setdefault(binary, name)
            if owner != name:
                errors.append(f"duplicate binary {binary}: {owner}, {name}")
    for name, folder in PRODUCTS.items():
        if paths.get(name) != root / "apps" / folder / "Cargo.toml":
            errors.append(f"missing product under apps/{folder}: {name}")
        elif binaries.get(name) != name:
            errors.append(f"missing product binary: {name}")
    employee = binaries.get("pg-employee")
    if employee != "pg-employee" or paths[employee] != root / "apps/graphite-company/pg-employee/Cargo.toml":
        errors.append("missing pg-employee binary under apps/graphite-company")
    for folder in LIBRARIES:
        path = root / "apps" / folder / "Cargo.toml"
        name = next((name for name, file in paths.items() if file == path), None)
        if not name:
            errors.append(f"missing shared library under apps/{folder}")
            continue
        kinds = {kind for target in packages[name]["targets"] for kind in target["kind"]}
        if "lib" not in kinds or "bin" in kinds:
            errors.append(f"expected a pure library under apps/{folder}: {name}")
    return errors


def check(root: Path) -> list[str]:
    metadata = json.loads(cargo(root, "metadata", "--no-deps", "--format-version", "1"))
    if Path(metadata["workspace_root"]) != root:
        raise ValueError(f"not a workspace root: {root}")
    packages = {p["name"]: p for p in metadata["packages"]}
    paths = {name: Path(p["manifest_path"]).resolve() for name, p in packages.items()}
    crates = {name for name, path in paths.items() if path.is_relative_to(root / "crates")}
    apps = {name for name, path in paths.items() if path.is_relative_to(root / "apps")}
    products = apps & PRODUCTS.keys()
    shared = {name for name in apps if paths[name].parent.relative_to(root / "apps").as_posix() in LIBRARIES}
    errors = check_layout(root, packages, paths)
    errors.extend(f"missing crate: {name}" for name in sorted(REQUIRED - crates))
    wrong_sources = []
    for name, package in packages.items():
        for dep in package["dependencies"]:
            target = dep["name"]
            if target in crates and (not dep.get("path") or
                                     Path(dep["path"]).resolve() != paths[target].parent):
                wrong_sources.append(f"{name} must use the workspace copy of {target}")
    if wrong_sources:
        # Cargo cannot resolve a bare -p name against multiple copies.
        return errors + wrong_sources
    if TOOLS in crates and "runtime" not in packages[TOOLS]["features"]:
        errors.append(f"missing feature: {TOOLS}/runtime")
    for package in sorted(crates | apps):
        graph = tree(root, package, "--all-features")
        bad = violations(package, graph, apps, shared)
        if bad:
            errors.append(f"{package} --all-features reaches {', '.join(sorted(bad))}")
    for product in sorted(products):
        errors.extend(check_product(root, product, packages[product]["features"]))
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
