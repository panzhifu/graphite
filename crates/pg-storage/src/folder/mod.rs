//! Portable project folders. Canvas files, assets and project.json survive
//! independently of the SQLite index. No database row owns an absolute path.
pub(crate) mod assets;
mod index;
pub(crate) mod paths;
#[cfg(test)]
mod tests;
mod trash;

use super::{SqliteProjectStore, now_secs};
use crate::{CANVAS_DIR, MANIFEST_FILE};
pub(in crate::sqlite_store) use paths::write_atomic;
use paths::{child, ensure_dir, is_canvas, portable, regular_entry, unused, valid_name, write_new};
use pg_model::{Document, DocumentId, ProjectId, ProjectManifest};
use rusqlite::params;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn read_manifest(root: &Path) -> Result<ProjectManifest, String> {
    let path = child(root, Path::new(MANIFEST_FILE))?;
    let data = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    ProjectManifest::from_json(&data)
}

impl SqliteProjectStore {
    pub fn folder_root(&self) -> Option<&Path> {
        self.folder_project.map(|_| self.projects_root.as_path())
    }

    pub fn create_folder(parent: &Path, name: &str) -> Result<(Self, ProjectManifest), String> {
        Self::initialize_folder(parent, name, None)
    }

    pub fn create_folder_with_canvas(
        parent: &Path,
        name: &str,
        doc: &Document,
        relative: &Path,
    ) -> Result<(Self, ProjectManifest), String> {
        Self::initialize_folder(parent, name, Some((doc, relative)))
    }

    fn initialize_folder(
        parent: &Path,
        name: &str,
        first: Option<(&Document, &Path)>,
    ) -> Result<(Self, ProjectManifest), String> {
        valid_name(name)?;
        if !parent.is_dir() {
            return Err(format!(
                "Choose an existing parent directory: {}",
                parent.display()
            ));
        }
        let root = parent.join(name);
        fs::create_dir(&root).map_err(|e| format!("{}: {e}", root.display()))?;
        let result = (|| {
            let manifest = ProjectManifest::new(ProjectId::new(), name, now_secs());
            write_new(&root.join(MANIFEST_FILE), manifest.to_json()?.as_bytes())?;
            ensure_dir(&root.join(CANVAS_DIR))?;
            let (store, mut manifest) = Self::open_folder(&root)?;
            if let Some((doc, relative)) = first {
                manifest = store.add_named_canvas(manifest.id, doc, relative)?;
            }
            Ok((store, manifest))
        })();
        // The directory was exclusively created by this invocation.
        if result.is_err()
            && let Err(e) = fs::remove_dir_all(&root)
        {
            return Err(format!(
                "Could not clean up new project {}: {e}",
                root.display()
            ));
        }
        result
    }

    pub fn open_folder(root: &Path) -> Result<(Self, ProjectManifest), String> {
        let root = std::path::absolute(root).map_err(|e| e.to_string())?;
        let manifest = read_manifest(&root)?;
        let canvases = root.join(CANVAS_DIR);
        if !regular_entry(&canvases)? || !canvases.is_dir() {
            return Err(format!("Missing canvas directory: {}", canvases.display()));
        }
        for dir in [
            ".graphite",
            ".graphite/recovery",
            ".graphite/thumbnails",
            ".graphite/cache",
            "assets",
            "assets/images",
            "assets/videos",
            "assets/audio",
            "assets/files",
            "exports",
        ] {
            ensure_dir(&root.join(dir))?;
        }
        let db = root.join(".graphite/project.db");
        for name in [
            "project.db",
            "project.db-wal",
            "project.db-shm",
            "project.db-journal",
        ] {
            regular_entry(&db.with_file_name(name))?;
        }
        let mut store = match Self::open(&db, &root).and_then(|store| {
            store.validate_index()?;
            Ok(store)
        }) {
            Ok(store) => store,
            Err(e)
                if e.contains("not a database")
                    || e.contains("disk image is malformed")
                    || e.starts_with("Incomplete project index") =>
            {
                Self::archive_corrupt_index(&db)?;
                Self::open(&db, &root)?
            }
            Err(e) => return Err(e),
        };
        store.folder_project = Some(manifest.id);
        let manifest = store.refresh_folder()?;
        Ok((store, manifest))
    }

    fn validate_index(&self) -> Result<(), String> {
        let tables: i64 = self
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN
              ('projects','canvases','assets','project_assets','canvas_assets','recent_projects')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if tables != 6 {
            return Err("Incomplete project index".into());
        }
        Ok(())
    }

    fn archive_corrupt_index(path: &Path) -> Result<(), String> {
        let archive = path.with_extension(format!("{}.damaged", ProjectId::new()));
        fs::create_dir(&archive).map_err(|e| e.to_string())?;
        for name in [
            "project.db",
            "project.db-wal",
            "project.db-shm",
            "project.db-journal",
        ] {
            let entry = path.with_file_name(name);
            if regular_entry(&entry)? {
                fs::rename(entry, archive.join(name)).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn project_folder(&self) -> Result<&Path, String> {
        self.folder_root()
            .ok_or_else(|| "Open a folder project first".into())
    }

    fn check_project(&self, project: ProjectId) -> Result<(), String> {
        if self.folder_project.is_some_and(|id| id != project) {
            return Err("Project identity mismatch".into());
        }
        Ok(())
    }

    fn canvas_root(&self) -> Result<PathBuf, String> {
        let dir = self.project_folder()?.join(CANVAS_DIR);
        if !regular_entry(&dir)? || !dir.is_dir() {
            return Err("Missing canvas directory".into());
        }
        Ok(dir)
    }

    pub fn save_workspace(&self, json: &str) -> Result<(), String> {
        let root = self.project_folder()?;
        regular_entry(&root.join(".graphite"))?;
        serde_json::from_str::<serde_json::Value>(json).map_err(|e| e.to_string())?;
        write_atomic(&root.join(".graphite/workspace.json"), json.as_bytes())
    }

    pub fn load_workspace(&self) -> Result<Option<String>, String> {
        let root = self.project_folder()?;
        regular_entry(&root.join(".graphite"))?;
        let path = root.join(".graphite/workspace.json");
        if !regular_entry(&path)? {
            return Ok(None);
        }
        fs::read_to_string(path)
            .map(Some)
            .map_err(|e| e.to_string())
    }

    pub fn rename_project(&self, name: &str) -> Result<ProjectManifest, String> {
        valid_name(name)?;
        let mut manifest = read_manifest(self.project_folder()?)?;
        manifest.name = name.into();
        manifest.updated_at = now_secs();
        self.save_folder_manifest(&manifest)?;
        self.read_manifest(manifest.id)
    }

    pub(in crate::sqlite_store) fn save_folder_manifest(
        &self,
        manifest: &ProjectManifest,
    ) -> Result<(), String> {
        self.check_project(manifest.id)?;
        valid_name(&manifest.name)?;
        let root = self.project_folder()?;
        let old = read_manifest(root)?;
        if old.id != manifest.id {
            return Err("Project identity mismatch".into());
        }
        if manifest
            .active_canvas
            .is_some_and(|id| !manifest.canvas_ids.contains(&id))
        {
            return Err("Canvas is not part of this project".into());
        }
        let previous = self.read_manifest(manifest.id)?;
        let mut ids = manifest.canvas_ids.clone();
        let mut known = previous.canvas_ids;
        ids.sort();
        known.sort();
        if ids != known {
            return Err("Canvas list changed. Refresh the project first.".into());
        }
        self.reconcile(manifest.clone()).map(|_| ())
    }

    pub fn canvas_files(&self, project: ProjectId) -> Result<Vec<(DocumentId, PathBuf)>, String> {
        self.check_project(project)?;
        let mut stmt = self
            .connection()
            .prepare(
                "SELECT canvas_id,relative_path FROM canvases
            WHERE project_id=?1 AND deleted_at IS NULL ORDER BY position",
            )
            .map_err(|e| e.to_string())?;
        stmt.query_map(params![project.to_string()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .map(|res| {
            let (id, path) = res.map_err(|e| e.to_string())?;
            Ok((
                DocumentId::parse(&id).map_err(|e| e.to_string())?,
                split_canvas_path(&path)?,
            ))
        })
        .collect()
    }

    pub(in crate::sqlite_store) fn canvas_relative(
        &self,
        project: ProjectId,
        canvas: DocumentId,
    ) -> Result<PathBuf, String> {
        self.check_project(project)?;
        let path: String = self
            .connection()
            .query_row(
                "SELECT relative_path FROM canvases
             WHERE project_id=?1 AND canvas_id=?2 AND deleted_at IS NULL",
                params![project.to_string(), canvas.to_string()],
                |row| row.get(0),
            )
            .map_err(|e| format!("Canvas {canvas} not found in project {project}: {e}"))?;
        split_canvas_path(&path)
    }

    pub(in crate::sqlite_store) fn registered_canvas_path(
        &self,
        project: ProjectId,
        canvas: DocumentId,
    ) -> Result<PathBuf, String> {
        let relative = self.canvas_relative(project, canvas)?;
        let base = if let Some(root) = self.folder_root() {
            if read_manifest(root)?.id != project {
                return Err("Project identity changed on disk".into());
            }
            self.canvas_root()?
        } else {
            let path = self.project_dir(project).join(CANVAS_DIR);
            regular_entry(&path)?;
            path
        };
        child(&base, &relative)
    }

    pub fn read_canvas_file(path: &Path) -> Result<Document, String> {
        Document::from_binary(&fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)
    }

    pub fn copy_canvas_as(
        &self,
        project: ProjectId,
        document: &Document,
        relative: &Path,
    ) -> Result<Document, String> {
        let mut copy = document.clone();
        copy.id = DocumentId::new();
        self.add_named_canvas(project, &copy, relative)?;
        Ok(copy)
    }

    pub fn add_named_canvas(
        &self,
        project: ProjectId,
        document: &Document,
        relative: &Path,
    ) -> Result<ProjectManifest, String> {
        self.check_project(project)?;
        if !is_canvas(relative) {
            return Err("Canvas files require a .graphite extension".into());
        }
        let path = child(&self.canvas_root()?, relative)?;
        unused(&path)?;
        let mut manifest = read_manifest(self.project_folder()?)?;
        self.check_project(manifest.id)?;
        if manifest.canvas_ids.contains(&document.id) {
            return Err("Duplicate canvas identity".into());
        }
        let bytes = document.to_binary()?;
        write_new(&path, &bytes)?;
        manifest.add_canvas(document.id, now_secs());
        let result = self.reconcile(manifest);
        if let Err(error) = result {
            self.ensure_canvas_identity(&path, document.id)?;
            fs::remove_file(&path)
                .map_err(|e| format!("{error}. Could not roll back {}: {e}", path.display()))?;
            self.refresh_folder()
                .map_err(|e| format!("{error}. Could not roll back index: {e}"))?;
            return Err(error);
        }
        result
    }

    pub fn create_folder_in(&self, relative: &Path) -> Result<(), String> {
        let path = child(&self.canvas_root()?, relative)?;
        fs::create_dir(&path).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn move_entry(&self, from: &Path, to: &Path) -> Result<(), String> {
        let base = self.canvas_root()?;
        let old = child(&base, from)?;
        let new = child(&base, to)?;
        if old.is_dir() && new.starts_with(&old) {
            return Err("A directory cannot be moved into itself".into());
        }
        if old.is_file() && (!is_canvas(from) || !is_canvas(to)) {
            return Err("Canvas files require a .graphite extension".into());
        }
        self.relocate(&old, &new)
    }

    pub fn trash_entry(&self, relative: &Path) -> Result<(), String> {
        let root = self.project_folder()?;
        let old = child(&self.canvas_root()?, relative)?;
        if !old.is_dir() && !is_canvas(relative) {
            return Err("Select a canvas or a canvas directory".into());
        }
        let trash = root.join(".graphite/trash");
        regular_entry(&root.join(".graphite"))?;
        ensure_dir(&trash)?;
        let new = trash.join(ProjectId::new().to_string()).join(relative);
        fs::create_dir_all(new.parent().ok_or("Missing parent")?).map_err(|e| e.to_string())?;
        self.relocate(&old, &new)
    }

    fn relocate(&self, old: &Path, new: &Path) -> Result<(), String> {
        unused(new)?;
        fs::rename(old, new).map_err(|e| format!("{}: {e}", old.display()))?;
        if let Err(e) = self.refresh_folder() {
            unused(old)?;
            fs::rename(new, old)
                .map_err(|rollback| format!("{e}. Cannot roll back file move: {rollback}"))?;
            return Err(e);
        }
        Ok(())
    }
}

fn split_canvas_path(path: &str) -> Result<PathBuf, String> {
    let relative = Path::new(path)
        .strip_prefix(CANVAS_DIR)
        .map_err(|e| e.to_string())?;
    portable(relative)?;
    if !is_canvas(relative) {
        return Err("Unexpected canvas path in index".into());
    }
    Ok(relative.to_path_buf())
}
