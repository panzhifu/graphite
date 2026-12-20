//! Reconstruct the catalog from file paths and fixed-size snapshot prefixes.
//! Full documents are read only for new files or when rebuilding a missing index.
use super::paths::{is_canvas, portable, regular_entry, write_atomic};
use super::{CANVAS_DIR, MANIFEST_FILE, SqliteProjectStore, now_secs, read_manifest};
use crate::error;
use pg_error::AppResult;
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

fn prefix(path: &Path) -> AppResult<(u32, DocumentId, u32, u32)> {
    let mut file = File::open(path).map_err(|e| error::io_at(path, e))?;
    let mut magic = [0; MAGIC.len()];
    let mut version = [0; 4];
    file.read_exact(&mut magic)
        .and_then(|_| file.read_exact(&mut version))
        .map_err(|e| error::io_at(path, e))?;
    let binary = u32::from_le_bytes(version);
    if magic != *MAGIC {
        return Err(
            error::corrupt(format!("Not a graphite canvas: {}", path.display()))
                .with_field("path", path.display().to_string()),
        );
    }
    if binary != BINARY_VERSION {
        return Err(pg_error::AppError::new(
            pg_error::ErrorCode::ProjectVersionUnsupported,
            format!("Unsupported binary document version {binary}; expected {BINARY_VERSION}"),
        )
        .with_field("path", path.display().to_string()));
    }
    let (snapshot, id, schema): (u32, DocumentId, u32) = bincode::deserialize_from(file.take(64))
        .map_err(|e| {
        error::corrupt(format!("Unreadable canvas header: {}", path.display())).with_source(e)
    })?;
    if snapshot != DocumentSnapshot::FORMAT_VERSION {
        return Err(pg_error::AppError::new(
            pg_error::ErrorCode::ProjectVersionUnsupported,
            format!(
                "Unsupported snapshot format version {snapshot}; expected {}",
                DocumentSnapshot::FORMAT_VERSION
            ),
        )
        .with_field("path", path.display().to_string()));
    }
    Ok((snapshot, id, schema, binary))
}

fn scan(
    root: &Path,
    canvases_only: bool,
    mut file: impl FnMut(&Path, &Path) -> AppResult<()>,
) -> AppResult<Vec<PathBuf>> {
    let mut paths = vec![PathBuf::new()];
    let mut folders = Vec::new();
    while let Some(dir) = paths.pop() {
        let current = root.join(&dir);
        for entry in fs::read_dir(&current).map_err(|e| error::io_at(&current, e))? {
            let entry = entry.map_err(|e| error::io_at(&current, e))?;
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let relative = dir.join(entry.file_name());
            let ty = entry.file_type().map_err(|e| error::io_at(&path, e))?;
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
    pub fn scan_exports(&self) -> AppResult<Vec<PathBuf>> {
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

    pub fn folders(&self) -> AppResult<Vec<PathBuf>> {
        scan(&self.canvas_root()?, true, |_, _| Ok(()))
    }

    pub(in crate::sqlite_store) fn ensure_canvas_identity(
        &self,
        path: &Path,
        expected: DocumentId,
    ) -> AppResult<()> {
        let (_, id, _, _) = prefix(path)?;
        if id != expected {
            return Err(error::stale(format!(
                "Canvas identity changed on disk: {}",
                path.display()
            ))
            .with_field("path", path.display().to_string()));
        }
        Ok(())
    }

    pub fn refresh_folder(&self) -> AppResult<ProjectManifest> {
        let manifest = read_manifest(self.project_folder()?)?;
        self.reconcile(manifest)
    }

    pub(super) fn reconcile(&self, mut manifest: ProjectManifest) -> AppResult<ProjectManifest> {
        let root = self.project_folder()?;
        let previous = read_manifest(root)?;
        let id = manifest.id;
        self.check_project(id)?;
        if previous.id != id {
            return Err(error::stale("Project identity changed"));
        }
        let mut files = BTreeMap::new();
        scan(&self.canvas_root()?, true, |relative, path| {
            let (snapshot, id, schema, binary) = prefix(path)?;
            let bytes = fs::metadata(path).map_err(|e| error::io_at(path, e))?.len();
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
                return Err(error::corrupt(format!(
                    "Duplicate canvas ID {id}. Import a copy to assign a new ID."
                ))
                .with_field("canvas_id", id.to_string()));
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
            .map_err(|e| error::sqlite("reading canvas index", e))?
            .query_map([id.to_string()], |r| r.get::<_, String>(0))
            .map_err(|e| error::sqlite("reading canvas index", e))?
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(|e| error::sqlite("reading canvas index", e))?;
        let tx = self
            .connection()
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting index transaction", e))?;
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
        )
        .map_err(|e| error::sqlite("saving project index row", e))?;
        // Reserve non-overlapping positions while preserving per-canvas foreign keys.
        tx.execute(
            "UPDATE canvases SET position=-position-1 WHERE project_id=?1",
            [id.to_string()],
        )
        .map_err(|e| error::sqlite("reordering canvas index", e))?;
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
            )
            .map_err(|e| error::sqlite("updating canvas index row", e))?;
        }
        tx.execute(
            "DELETE FROM canvases WHERE project_id=?1 AND position<0",
            [id.to_string()],
        )
        .map_err(|e| error::sqlite("removing stale canvas index rows", e))?;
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
            return Err(error::sqlite("committing canvas index", error));
        }
        Ok(manifest)
    }
}
