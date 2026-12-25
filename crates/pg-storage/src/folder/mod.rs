//! Portable project folders. Canvas files, assets and project.json survive
//! independently of the SQLite index. No database row owns an absolute path.
pub(crate) mod assets;
mod index;
pub(crate) mod paths;
#[cfg(test)]
mod tests;
mod trash;

use super::{SqliteProjectStore, now_secs};
use crate::{CANVAS_DIR, MANIFEST_FILE, error};
use paths::write_atomic;
use paths::{child, ensure_dir, is_canvas, portable, regular_entry, unused, valid_name, write_new};
use pg_error::{AppResult, ErrorCode};
use pg_model::{Document, DocumentId, ProjectId, ProjectManifest};
use rusqlite::params;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn read_manifest(root: &Path) -> AppResult<ProjectManifest> {
    let path = child(root, Path::new(MANIFEST_FILE))?;
    let data = fs::read_to_string(&path).map_err(|e| error::io_at(&path, e))?;
    ProjectManifest::from_json(&data)
}

impl SqliteProjectStore {
    pub fn folder_root(&self) -> Option<&Path> {
        self.folder_project.map(|_| self.projects_root.as_path())
    }

    pub fn create_folder(parent: &Path, name: &str) -> AppResult<(Self, ProjectManifest)> {
        Self::initialize_folder(parent, name, None)
    }

    pub fn create_folder_with_canvas(
        parent: &Path,
        name: &str,
        doc: &Document,
        relative: &Path,
    ) -> AppResult<(Self, ProjectManifest)> {
        Self::initialize_folder(parent, name, Some((doc, relative)))
    }

    fn initialize_folder(
        parent: &Path,
        name: &str,
        first: Option<(&Document, &Path)>,
    ) -> AppResult<(Self, ProjectManifest)> {
        valid_name(name)?;
        if !parent.is_dir() {
            return Err(error::invalid(format!(
                "Choose an existing parent directory: {}",
                parent.display()
            )));
        }
        let root = parent.join(name);
        fs::create_dir(&root).map_err(|e| error::io_at(&root, e))?;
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
            return Err(error::io_at(&root, e).context("could not clean up new project"));
        }
        result
    }

    pub fn open_folder(root: &Path) -> AppResult<(Self, ProjectManifest)> {
        let root = std::path::absolute(root).map_err(|e| error::io_at(root, e))?;
        let manifest = read_manifest(&root)?;
        let canvases = root.join(CANVAS_DIR);
        if !regular_entry(&canvases)? || !canvases.is_dir() {
            return Err(error::corrupt(format!(
                "Missing canvas directory: {}",
                canvases.display()
            ))
            .with_field("path", canvases.display().to_string()));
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
            Err(e) if e.code == ErrorCode::ProjectCorrupted => {
                Self::archive_corrupt_index(&db)?;
                Self::open(&db, &root)?
            }
            Err(e) => return Err(e),
        };
        store.folder_project = Some(manifest.id);
        let manifest = store.refresh_folder()?;
        Ok((store, manifest))
    }

    fn validate_index(&self) -> AppResult<()> {
        let tables: i64 = self
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN
              ('projects','canvases','assets','project_assets','canvas_assets','recent_projects')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| error::sqlite("reading project index schema", e))?;
        if tables != 6 {
            return Err(error::corrupt("Incomplete project index"));
        }
        Ok(())
    }

    fn archive_corrupt_index(path: &Path) -> AppResult<()> {
        let archive = path.with_extension(format!("{}.damaged", ProjectId::new()));
        fs::create_dir(&archive).map_err(|e| error::io_at(&archive, e))?;
        for name in [
            "project.db",
            "project.db-wal",
            "project.db-shm",
            "project.db-journal",
        ] {
            let entry = path.with_file_name(name);
            if regular_entry(&entry)? {
                fs::rename(&entry, archive.join(name)).map_err(|e| error::io_at(&entry, e))?;
            }
        }
        Ok(())
    }

    fn project_folder(&self) -> AppResult<&Path> {
        self.folder_root()
            .ok_or_else(|| error::invalid("Open a folder project first"))
    }

    fn check_project(&self, project: ProjectId) -> AppResult<()> {
        if self.folder_project.is_some_and(|id| id != project) {
            return Err(error::stale("Project identity mismatch"));
        }
        Ok(())
    }

    fn canvas_root(&self) -> AppResult<PathBuf> {
        let dir = self.project_folder()?.join(CANVAS_DIR);
        if !regular_entry(&dir)? || !dir.is_dir() {
            return Err(error::corrupt("Missing canvas directory"));
        }
        Ok(dir)
    }

    pub fn save_workspace(&self, json: &str) -> AppResult<()> {
        let root = self.project_folder()?;
        regular_entry(&root.join(".graphite"))?;
        serde_json::from_str::<serde_json::Value>(json)
            .map_err(|e| error::json("invalid workspace JSON", e))?;
        write_atomic(&root.join(".graphite/workspace.json"), json.as_bytes())
    }

    pub fn load_workspace(&self) -> AppResult<Option<String>> {
        let root = self.project_folder()?;
        regular_entry(&root.join(".graphite"))?;
        let path = root.join(".graphite/workspace.json");
        if !regular_entry(&path)? {
            return Ok(None);
        }
        fs::read_to_string(&path)
            .map(Some)
            .map_err(|e| error::io_at(&path, e))
    }

    pub fn rename_project(&self, name: &str) -> AppResult<ProjectManifest> {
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
    ) -> AppResult<()> {
        self.check_project(manifest.id)?;
        valid_name(&manifest.name)?;
        let root = self.project_folder()?;
        let old = read_manifest(root)?;
        if old.id != manifest.id {
            return Err(error::stale("Project identity mismatch"));
        }
        if manifest
            .active_canvas
            .is_some_and(|id| !manifest.canvas_ids.contains(&id))
        {
            return Err(error::invalid("Canvas is not part of this project"));
        }
        let previous = self.read_manifest(manifest.id)?;
        let mut ids = manifest.canvas_ids.clone();
        let mut known = previous.canvas_ids;
        ids.sort();
        known.sort();
        if ids != known {
            return Err(error::stale(
                "Canvas list changed. Refresh the project first.",
            ));
        }
        self.reconcile(manifest.clone()).map(|_| ())
    }

    pub fn canvas_files(&self, project: ProjectId) -> AppResult<Vec<(DocumentId, PathBuf)>> {
        self.check_project(project)?;
        self.check_canvas_versions(project)?;
        let mut stmt = self
            .connection()
            .prepare(
                "SELECT canvas_id,relative_path FROM canvases
            WHERE project_id=?1 AND deleted_at IS NULL ORDER BY position",
            )
            .map_err(|e| error::sqlite("reading canvas list", e))?;
        let rows = stmt
            .query_map(params![project.to_string()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| error::sqlite("reading canvas list", e))?;
        let mut result = Vec::new();
        for res in rows {
            let (id, path) = res.map_err(|e| error::sqlite("reading canvas list", e))?;
            let id = DocumentId::parse(&id)
                .map_err(|e| error::corrupt("invalid canvas ID in index").with_source(e))?;
            result.push((id, split_canvas_path(&path)?));
        }
        Ok(result)
    }

    pub(in crate::sqlite_store) fn canvas_relative(
        &self,
        project: ProjectId,
        canvas: DocumentId,
    ) -> AppResult<PathBuf> {
        self.check_project(project)?;
        let (path, binary, format): (String, u32, u32) = self
            .connection()
            .query_row(
                "SELECT relative_path, binary_version, snapshot_format_version FROM canvases
             WHERE project_id=?1 AND canvas_id=?2 AND deleted_at IS NULL",
                params![project.to_string(), canvas.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(|e| {
                if e == rusqlite::Error::QueryReturnedNoRows {
                    error::not_found(format!("Canvas {canvas} not found in project {project}"))
                        .with_field("canvas", canvas.to_string())
                        .with_field("project", project.to_string())
                } else {
                    error::sqlite("reading canvas path", e)
                }
            })?;
        pg_model::DocumentSnapshot::check_versions(binary, format)?;
        split_canvas_path(&path)
    }

    pub(in crate::sqlite_store) fn registered_canvas_path(
        &self,
        project: ProjectId,
        canvas: DocumentId,
    ) -> AppResult<PathBuf> {
        let relative = self.canvas_relative(project, canvas)?;
        let base = if let Some(root) = self.folder_root() {
            if read_manifest(root)?.id != project {
                return Err(error::stale("Project identity changed on disk"));
            }
            self.canvas_root()?
        } else {
            let path = self.project_dir(project).join(CANVAS_DIR);
            regular_entry(&path)?;
            path
        };
        child(&base, &relative)
    }

    pub fn read_canvas_file(path: &Path) -> AppResult<Document> {
        crate::canvas_file::decode(&fs::read(path).map_err(|e| error::io_at(path, e))?)
    }

    pub fn copy_canvas_as(
        &self,
        project: ProjectId,
        document: &Document,
        relative: &Path,
    ) -> AppResult<Document> {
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
    ) -> AppResult<ProjectManifest> {
        self.check_project(project)?;
        if !is_canvas(relative) {
            return Err(error::invalid("Canvas files require a .graphite extension"));
        }
        let path = child(&self.canvas_root()?, relative)?;
        unused(&path)?;
        let mut manifest = read_manifest(self.project_folder()?)?;
        self.check_project(manifest.id)?;
        if manifest.canvas_ids.contains(&document.id) {
            return Err(error::corrupt("Duplicate canvas identity"));
        }
        let bytes = document.to_binary()?;
        write_new(&path, &bytes)?;
        manifest.add_canvas(document.id, now_secs());
        let result = self.reconcile(manifest);
        if let Err(error) = result {
            let message = error.to_string();
            self.ensure_canvas_identity(&path, document.id)?;
            fs::remove_file(&path).map_err(|e| error::io_at(&path, e).context(message.clone()))?;
            self.refresh_folder().map_err(|e| e.context(message))?;
            return Err(error);
        }
        self.observe_canvas(project, document.id, &bytes);
        result
    }

    pub fn create_folder_in(&self, relative: &Path) -> AppResult<()> {
        let path = child(&self.canvas_root()?, relative)?;
        fs::create_dir(&path).map_err(|e| error::io_at(&path, e))
    }

    pub fn move_entry(&self, from: &Path, to: &Path) -> AppResult<()> {
        let base = self.canvas_root()?;
        let old = child(&base, from)?;
        let new = child(&base, to)?;
        if old.is_dir() && new.starts_with(&old) {
            return Err(error::invalid("A directory cannot be moved into itself"));
        }
        if old.is_file() && (!is_canvas(from) || !is_canvas(to)) {
            return Err(error::invalid("Canvas files require a .graphite extension"));
        }
        self.relocate(&old, &new)
    }

    pub fn trash_entry(&self, relative: &Path) -> AppResult<()> {
        let root = self.project_folder()?;
        let old = child(&self.canvas_root()?, relative)?;
        if !old.is_dir() && !is_canvas(relative) {
            return Err(error::invalid("Select a canvas or a canvas directory"));
        }
        let trash = root.join(".graphite/trash");
        regular_entry(&root.join(".graphite"))?;
        ensure_dir(&trash)?;
        let new = trash.join(ProjectId::new().to_string()).join(relative);
        let parent = new
            .parent()
            .ok_or_else(|| error::invalid("Missing parent"))?;
        fs::create_dir_all(parent).map_err(|e| error::io_at(parent, e))?;
        self.relocate(&old, &new)
    }

    fn relocate(&self, old: &Path, new: &Path) -> AppResult<()> {
        unused(new)?;
        fs::rename(old, new).map_err(|e| error::io_at(old, e))?;
        if let Err(e) = self.refresh_folder() {
            unused(old)?;
            fs::rename(new, old)
                .map_err(|rollback| error::io_at(new, rollback).context(e.to_string()))?;
            return Err(e);
        }
        Ok(())
    }
}

fn split_canvas_path(path: &str) -> AppResult<PathBuf> {
    let relative = Path::new(path)
        .strip_prefix(CANVAS_DIR)
        .map_err(|_| error::corrupt("Unexpected canvas path in index"))?;
    portable(relative)?;
    if !is_canvas(relative) {
        return Err(error::corrupt("Unexpected canvas path in index"));
    }
    Ok(relative.to_path_buf())
}
