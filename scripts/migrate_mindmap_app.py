from pathlib import Path
import shutil

root = Path("D:/Github/graphite-mindmap")
source = root / "crates" / "pg-app"
destination = root / "apps" / "graphite-mindmap"
if destination.exists():
    raise SystemExit(f"destination already exists: {destination}")
(root / "apps").mkdir(exist_ok=True)
shutil.move(str(source), str(destination))

root_cargo = root / "Cargo.toml"
text = root_cargo.read_text(encoding="utf-8")
text = text.replace('"crates/pg-app"', '"apps/graphite-mindmap"')
text = text.replace(
    'default-members = ["crates/pg-geometry", "crates/pg-model", "crates/pg-app"]',
    'default-members = ["crates/pg-geometry", "crates/pg-model", "apps/graphite-mindmap"]',
)
root_cargo.write_text(text, encoding="utf-8")

app_cargo = destination / "Cargo.toml"
app_text = app_cargo.read_text(encoding="utf-8")
app_text = app_text.replace(
    'pg-agent-core = { path = "../pg-agent-core" }',
    'pg-agent-core = { path = "../../crates/pg-agent-core" }',
)
app_cargo.write_text(app_text, encoding="utf-8")
