#!/usr/bin/env python3
"""Exercise the checks with local, dependency-free Cargo fixtures."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class Checks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def write(self, path, text):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")

    def run_check(self, script, expected):
        command = [
            sys.executable, "-I", "-B", str(Path(__file__).with_name(script)),
            "--root", str(self.root),
        ]
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
        return result.stderr

    def test_line_limit(self):
        files = [
            "crates/a/build.rs", "crates/a/tests/case.rs", "apps/a/examples/demo.rs",
            "apps/b/model/src/lib.rs", "apps/b/model/tests/case.rs",
        ]
        for path in files:
            self.write(path, "x\n" * 800)
        self.write("apps/b/target/debug/build/output.rs", "x\n" * 801)
        self.run_check("check_file_lines.py", 0)
        for path in files:
            self.write(path, "x\n" * 800 + "x")
        errors = self.run_check("check_file_lines.py", 1)
        for path in files:
            self.assertIn(f"801  {Path(path)}", errors)
        self.assertNotIn("output.rs", errors)

    def package(self, path, manifest="", *, name=None):
        name = name or Path(path).name
        self.write(f"{path}/src/lib.rs", "")
        self.write(f"{path}/Cargo.toml", f'[package]\nname="{name}"\nversion="0.1.0"\n'
                   f'edition="2021"\n{manifest}')

    def workspace(self):
        self.write("Cargo.toml", '[workspace]\nresolver="2"\nmembers=["crates/*","apps/*","apps/graphite-company/pg-employee","apps/graphite-mindmap/model"]')
        for name in ["pg-model", "pg-interaction", "pg-canvas-ui", "pg-agent-canvas-host",
                     "pg-workflow", "gpui-kit"]:
            self.package(f"crates/{name}")
        self.package("crates/pg-tool-api", '[features]\ndefault=["runtime"]\nruntime=[]')
        self.package("crates/pg-agent-core", '''
[dependencies]
pg-tool-api = {path="../pg-tool-api", default-features=false}
[dev-dependencies]
pg-tool-api = {path="../pg-tool-api", features=["runtime"]}
''')
        self.package("apps/graphite-notes")
        self.package("apps/graphite-mindmap/model", name="mindmap-model")
        self.package("apps/graphite-company/pg-employee")
        self.write("apps/graphite-company/pg-employee/src/main.rs", "fn main() {}")
        self.package("apps/graphite-company/model")
        for app in ["pg-app", "graphite-mindmap", "graphite-company"]:
            folder = "graphite-editor" if app == "pg-app" else app
            self.write(f"apps/{folder}/src/main.rs", "fn main() {}")
            self.package(f"apps/{folder}", '''
[features]
default = ["agent"]
agent = ["dep:pg-agent-core"]
workflow = ["dep:pg-workflow"]
[dependencies]
model = {path="../graphite-company/model"}
pg-agent-core = {path="../../crates/pg-agent-core", optional=true}
pg-workflow = {path="../../crates/pg-workflow", optional=true}
''', name=app)

        with (self.root / "apps/graphite-company/Cargo.toml").open("a", encoding="utf-8") as file:
            file.write('pg-employee={path="pg-employee"}\n')

    def architecture(self, expected):
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.root,
                       check=True, capture_output=True)
        lock = self.root / "Cargo.lock"
        before = lock.read_bytes()
        errors = self.run_check("check_architecture.py", expected)
        self.assertEqual(lock.read_bytes(), before)
        return errors

    def test_products_share_model_and_core_uses_contract_only(self):
        self.workspace()
        self.architecture(0)

    def test_normal_dependencies_and_feature_leaks(self):
        self.workspace()
        self.package("crates/pg-agent-core", '[dependencies]\npg-tool-api={path="../pg-tool-api"}')
        self.package("crates/pg-agent-canvas-host", '[dependencies]\ngpui-kit={path="../gpui-kit"}')
        self.package("crates/bridge", '[dependencies]\npg-agent-core={path="../pg-agent-core"}')
        self.package("crates/pg-model", '[dependencies]\nbridge={path="../bridge"}')
        self.package("crates/pg-workflow", '[dependencies]\nbridge={path="../bridge"}')
        self.package("crates/pg-interaction", '[dependencies]\nmodel={path="../../apps/graphite-company/model"}')
        with (self.root / "apps/graphite-editor/Cargo.toml").open("a", encoding="utf-8") as file:
            file.write('graphite-company={path="../graphite-company",optional=true}\n')
        errors = self.architecture(1)
        for expected in [
            "pg-agent-core --all-features reaches pg-tool-api/runtime",
            "pg-agent-canvas-host --all-features reaches gpui-kit",
            "pg-model --all-features reaches pg-agent-core",
            "pg-interaction --all-features reaches model",
            "pg-app --all-features reaches graphite-company",
            "pg-app --no-default-features --features workflow reaches pg-agent-core",
        ]:
            self.assertIn(expected, errors)
        self.assertNotIn("pg-app --no-default-features reaches", errors)

    def test_tool_runtime_cannot_import_canvas(self):
        self.workspace()
        self.package("crates/pg-tool-api", '''
[features]
runtime = ["dep:pg-model"]
[dependencies]
pg-model = {path="../pg-model", optional=true}
''')
        errors = self.architecture(1)
        self.assertIn("pg-tool-api --all-features reaches pg-model", errors)
        self.assertNotIn("pg-agent-core --all-features reaches", errors)

    def test_one_missing_product_and_missing_libraries(self):
        self.workspace()
        self.write("Cargo.toml", '[workspace]\nresolver="2"\nmembers=["crates/*", "apps/graphite-editor", "apps/graphite-company"]')
        errors = self.architecture(1)
        for text in ("missing product under apps/graphite-mindmap", "apps/graphite-mindmap/model",
                     "apps/graphite-notes"):
            self.assertIn(text, errors)

    def test_shared_libraries_cannot_wrap_a_product_or_ui(self):
        self.workspace()
        self.package("apps/graphite-notes", '[dependencies]\npg-app={path="../graphite-editor"}')
        self.package("apps/graphite-mindmap/model", '[dependencies]\ngpui-kit={path="../../../crates/gpui-kit"}',
                     name="mindmap-model")
        errors = self.architecture(1)
        self.assertRegex(errors, r"graphite-notes --all-features reaches .*pg-app")
        self.assertIn("mindmap-model --all-features reaches gpui-kit", errors)

    def test_separate_binary_names_and_feature_wiring(self):
        self.workspace()
        self.write("apps/graphite-company/src/bin/pg-app.rs", "fn main() {}")
        path = self.root / "apps/graphite-mindmap/Cargo.toml"
        text = path.read_text(encoding="utf-8").replace('agent = ["dep:pg-agent-core"]', 'agent = []')
        path.write_text(text.replace('workflow = ["dep:pg-workflow"]', 'disabled = []'), encoding="utf-8")
        errors = self.architecture(1)
        self.assertIn("duplicate binary pg-app", errors)
        self.assertIn("missing feature: graphite-mindmap/workflow", errors)
        self.assertIn("graphite-mindmap --no-default-features --features agent does not include pg-agent-core", errors)

    def test_employee_code_is_private_to_company(self):
        self.workspace()
        with (self.root / "apps/graphite-editor/Cargo.toml").open("a", encoding="utf-8") as file:
            file.write('pg-employee={path="../graphite-company/pg-employee"}\n')
        errors = self.architecture(1)
        self.assertIn("pg-app --all-features reaches pg-employee", errors)
        self.assertNotIn("graphite-company --all-features reaches pg-employee", errors)

    def test_cannot_substitute_a_private_copy_of_a_framework_crate(self):
        self.workspace()
        with (self.root / "Cargo.toml").open("a", encoding="utf-8") as file:
            file.write('\nexclude=["private/pg-model"]\n')
        self.package("private/pg-model")
        private = self.root / "private/pg-model/Cargo.toml"
        text = private.read_text(encoding="utf-8").replace("0.1.0", "0.2.0")
        private.write_text(text, encoding="utf-8")
        with (self.root / "apps/graphite-editor/Cargo.toml").open("a", encoding="utf-8") as file:
            file.write('pg-model={path="../../private/pg-model"}\n')
        errors = self.architecture(1)
        self.assertIn("pg-app must use the workspace copy of pg-model", errors)

    def test_missing_lock_is_not_generated(self):
        self.workspace()
        errors = self.run_check("check_architecture.py", 1)
        self.assertIn("--locked", errors)
        self.assertFalse((self.root / "Cargo.lock").exists())

    def test_missing_components(self):
        self.write("Cargo.toml", '[workspace]\nmembers=["crates/pg-model"]')
        self.package("crates/pg-model")
        errors = self.architecture(1)
        self.assertIn("missing crate: pg-tool-api", errors)
        self.assertIn("missing product under apps", errors)


if __name__ == "__main__":
    unittest.main()
