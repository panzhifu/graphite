//! Reconstruct the catalog from file paths and fixed-size snapshot prefixes.
//! Full documents are read only for new files or when rebuilding a missing index.
use super::paths::{is_canvas, portable, regular_entry, write_atomic};
use super::{CANVAS_DIR, MANIFEST_FILE, SqliteProjectStore, now_secs, read_manifest};
use pg_model::{BINARY_VERSION, DocumentId, DocumentSnapshot, MAGIC, ProjectManifest};
use rusqlite::params;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

struct Canvas {
    id: DocumentId,
    snapshot: u32,
    schema: u32,
    binary: u32,
    path: String,
    bytes: u64,
}

fn prefix(path: &Path) -> Result<(u32, DocumentId, u32, u32), String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut magic = [0; MAGIC.len()];
    let mut version = [0; 4];
    file.read_exact(&mut magic)
        .and_then(|_| file.read_exact(&mut version))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let binary = u32::from_le_bytes(version);
    if magic != *MAGIC || !(2..=BINARY_VERSION).contains(&binary) {
        return Err(format!(
            "Unrecognized or unsupported canvas: {}",
            path.display()
        ));
    }
    let (snapshot, id, schema): (u32, DocumentId, u32) =
        bincode::deserialize_from(file.take(64)).map_err(|e| format!("{}: {e}", path.display()))?;
    if snapshot != DocumentSnapshot::FORMAT_VERSION {
        return Err(format!("Unsupported snapshot: {}", path.display()));
    }
    Ok((snapshot, id, schema, binary))
}

fn scan(
    root: &Path,
    canvases_only: bool,
    mut file: impl FnMut(&Path, &Path) -> Result<(), String>,
) -> Result<Vec<PathBuf>, String> {
    let mut paths = vec![PathBuf::new()];
    let mut folders = Vec::new();
    while let Some(dir) = paths.pop() {
        for entry in fs::read_dir(root.join(&dir)).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let relative = dir.join(entry.file_name());
            let ty = entry.file_type().map_err(|e| e.to_string())?;
            if ty.is_symlink() {
                continue;
            }
            if ty.is_dir() {
                regular_entry(&path)?;
                portable(&relative)?;
                folders.push(relative.clone());
                paths.push(relative);
            } else if ty.is_file() && (!canvases_only || is_canvas(&relative)) {
                regular_entry(&path)?;
                file(&relative, &path)?;
            }
        }
    }
    folders.sort();
    Ok(folders)
}

impl SqliteProjectStore {
    pub fn scan_exports(&self) -> Result<Vec<PathBuf>, String> {
        let root = self.project_folder()?.join("exports");
        regular_entry(&root)?;
        let mut result = Vec::new();
        scan(&root, false, |path, _| {
            portable(path)?;
            result.push(path.to_path_buf());
            Ok(())
        })?;
        result.sort();
        Ok(result)
    }

    pub fn folders(&self) -> Result<Vec<PathBuf>, String> {
        scan(&self.canvas_root()?, true, |_, _| Ok(()))
    }

    pub(in crate::sqlite_store) fn ensure_canvas_identity(
        &self,
        path: &Path,
        expected: DocumentId,
    ) -> Result<(), String> {
        let (_, id, _, _) = prefix(path)?;
        if id != expected {
            return Err(format!(
                "Canvas identity changed on disk: {}",
                path.display()
            ));
        }
        Ok(())
    }

    pub fn refresh_folder(&self) -> Result<ProjectManifest, String> {
        let manifest = read_manifest(self.project_folder()?)?;
        self.reconcile(manifest)
    }

    pub(super) fn reconcile(
        &self,
        mut manifest: ProjectManifest,
    ) -> Result<ProjectManifest, String> {
        let root = self.project_folder()?;
        let previous = read_manifest(root)?;
        let id = manifest.id;
        self.check_project(id)?;
        if previous.id != id {
            return Err("Project identity changed".into());
        }
        let mut files = BTreeMap::new();
        scan(&self.canvas_root()?, true, |relative, path| {
            let (snapshot, id, schema, binary) = prefix(path)?;
            let bytes = fs::metadata(path).map_err(|e| e.to_string())?.len();
            let path = format!("{CANVAS_DIR}/{}", portable(relative)?);
            if files
                .insert(
                    id,
                    Canvas {
                        id,
                        snapshot,
                        schema,
                        binary,
                        path,
                        bytes,
                    },
                )
                .is_some()
            {
                return Err(format!(
                    "Duplicate canvas ID {id}. Import a copy to assign a new ID."
                ));
            }
            Ok(())
        })?;
        let mut seen = BTreeSet::new();
        manifest
            .canvas_ids
            .retain(|canvas| files.contains_key(canvas) && seen.insert(*canvas));
        manifest
            .canvas_ids
            .extend(files.keys().filter(|id| !seen.contains(id)).copied());
        if manifest
            .active_canvas
            .is_none_or(|canvas| !files.contains_key(&canvas))
        {
            manifest.active_canvas = manifest.canvas_ids.first().copied();
        }
        let now = now_secs();
        if manifest != previous {
            manifest.updated_at = now;
        }
        let known: BTreeSet<_> = self
            .connection()
            .prepare("SELECT canvas_id FROM canvases WHERE project_id=?1 AND deleted_at IS NULL")
            .map_err(|e| e.to_string())?
            .query_map([id.to_string()], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        let tx = self
            .connection()
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO projects(id,name,format_version,active_canvas_id,root_path,created_at,updated_at)
             VALUES (?1,?2,?3,?4,'.',?5,?6)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,active_canvas_id=excluded.active_canvas_id,
                 updated_at=excluded.updated_at,deleted_at=NULL",
            params![
                id.to_string(),
                manifest.name,
                manifest.format_version,
                manifest.active_canvas.map(|id|id.to_string()),
                manifest.created_at as i64,
                manifest.updated_at as i64
            ],
        ).map_err(|e| e.to_string())?;
        // Reserve non-overlapping positions while preserving per-canvas foreign keys.
        tx.execute(
            "UPDATE canvases SET position=-position-1 WHERE project_id=?1",
            [id.to_string()],
        )
        .map_err(|e| e.to_string())?;
        for (position, key) in manifest.canvas_ids.iter().enumerate() {
            let c = &files[key];
            tx.execute("INSERT INTO canvases(project_id,canvas_id,position,relative_path,snapshot_format_version,
                    binary_version,document_schema_version,byte_size,created_at,updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)
                 ON CONFLICT(project_id,canvas_id) DO UPDATE SET
                   position=excluded.position, relative_path=excluded.relative_path,
                   snapshot_format_version=excluded.snapshot_format_version,binary_version=excluded.binary_version,
                   document_schema_version=excluded.document_schema_version,byte_size=excluded.byte_size,deleted_at=NULL",
                params![
                    id.to_string(),
                    c.id.to_string(),
                    position as i64,
                    c.path,
                    c.snapshot,
                    c.binary,
                    c.schema,
                    c.bytes as i64,
                    now as i64
                ],
            ).map_err(|e| e.to_string())?;
        }
        tx.execute(
            "DELETE FROM canvases WHERE project_id=?1 AND position<0",
            [id.to_string()],
        )
        .map_err(|e| e.to_string())?;
        self.scan_assets(id)?;
        for c in files
            .values()
            .filter(|f| !known.contains(&f.id.to_string()))
        {
            let document = Self::read_canvas_file(&root.join(&c.path))?;
            self.persist_assets(id, &document)?;
            self.index_asset_links(id, &document)?;
        }
        let changed = manifest != previous;
        if changed {
            write_atomic(&root.join(MANIFEST_FILE), manifest.to_json()?.as_bytes())?;
        }
        if let Err(error) = tx.commit() {
            if changed {
                write_atomic(&root.join(MANIFEST_FILE), previous.to_json()?.as_bytes())?;
            }
            return Err(error.to_string());
        }
        Ok(manifest)
    }
}
