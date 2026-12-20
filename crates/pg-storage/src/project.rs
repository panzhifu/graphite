//! Project (剧目) storage: one directory per project holding a versioned
//! manifest, one `.graphite` file per canvas, and a content-addressed asset
//! library. Canvas persistence reuses `FileSystemStore` so the existing
//! atomic write path and `DocumentSnapshot` format stay authoritative.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use pg_error::AppResult;
use pg_model::{AssetRef, Document, DocumentId, ProjectId, ProjectManifest};

use crate::{DocumentStore, FileSystemStore, error};

pub const MANIFEST_FILE: &str = "project.json";
pub const CANVAS_DIR: &str = "canvases";
pub const ASSET_DIR: &str = "assets";

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// A store rooted at a directory of projects. Each project is its own folder.
#[derive(Debug, Clone)]
pub struct ProjectStore {
    root: PathBuf,
}

impl ProjectStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn project_dir(&self, id: ProjectId) -> PathBuf {
        self.root.join(id.to_string())
    }

    fn manifest_path(&self, id: ProjectId) -> PathBuf {
        self.project_dir(id).join(MANIFEST_FILE)
    }

    fn canvas_store(&self, id: ProjectId) -> FileSystemStore {
        FileSystemStore::new(self.project_dir(id).join(CANVAS_DIR))
    }

    fn asset_dir(&self, id: ProjectId) -> PathBuf {
        self.project_dir(id).join(ASSET_DIR)
    }

    pub fn create(&mut self, name: impl Into<String>) -> AppResult<ProjectManifest> {
        let id = ProjectId::new();
        let manifest = ProjectManifest::new(id, name, now_secs());
        let dir = self.project_dir(id);
        fs::create_dir_all(dir.join(CANVAS_DIR))
            .map_err(|e| error::io_at(&dir.join(CANVAS_DIR), e))?;
        fs::create_dir_all(dir.join(ASSET_DIR))
            .map_err(|e| error::io_at(&dir.join(ASSET_DIR), e))?;
        self.write_manifest(&manifest)?;
        Ok(manifest)
    }

    pub fn save_manifest(&mut self, manifest: &ProjectManifest) -> AppResult<()> {
        self.write_manifest(manifest)
    }

    fn write_manifest(&self, manifest: &ProjectManifest) -> AppResult<()> {
        let path = self.manifest_path(manifest.id);
        let tmp = path.with_extension("json.tmp");
        let mut file = fs::File::create(&tmp).map_err(|e| error::io_at(&tmp, e))?;
        file.write_all(manifest.to_json()?.as_bytes())
            .map_err(|e| error::io_at(&tmp, e))?;
        file.sync_all().map_err(|e| error::io_at(&tmp, e))?;
        fs::rename(&tmp, &path).map_err(|e| error::io_at(&tmp, e))
    }

    pub fn open(&self, id: ProjectId) -> AppResult<ProjectManifest> {
        let path = self.manifest_path(id);
        let text = fs::read_to_string(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                error::not_found(format!("project manifest not found: {}", path.display()))
                    .with_source(e)
                    .with_field("project_id", id.to_string())
            } else {
                error::io_at(&path, e)
            }
        })?;
        ProjectManifest::from_json(&text)
    }

    /// List projects by scanning manifest files.
    pub fn list(&self) -> AppResult<Vec<ProjectManifest>> {
        let mut result = Vec::new();
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(result),
            Err(error) => return Err(error::io_at(&self.root, error)),
        };
        for entry in entries {
            let entry = entry.map_err(|e| error::io_at(&self.root, e))?;
            let path = entry.path().join(MANIFEST_FILE);
            if !path.is_file() {
                continue;
            }
            let text = fs::read_to_string(&path).map_err(|e| error::io_at(&path, e))?;
            if let Ok(manifest) = ProjectManifest::from_json(&text) {
                result.push(manifest);
            }
        }
        result.sort_by_key(|manifest| manifest.updated_at);
        Ok(result)
    }

    pub fn add_canvas(
        &mut self,
        project_id: ProjectId,
        document: &Document,
    ) -> AppResult<ProjectManifest> {
        let mut manifest = self.open(project_id)?;
        self.canvas_store(project_id).save(document)?;
        manifest.add_canvas(document.id, now_secs());
        self.write_manifest(&manifest)?;
        Ok(manifest)
    }

    pub fn load_canvas(&self, project_id: ProjectId, canvas_id: DocumentId) -> AppResult<Document> {
        self.canvas_store(project_id).load(canvas_id)
    }

    pub fn save_canvas(&mut self, project_id: ProjectId, document: &Document) -> AppResult<()> {
        self.canvas_store(project_id).save(document)
    }

    pub fn remove_canvas(
        &mut self,
        project_id: ProjectId,
        canvas_id: DocumentId,
    ) -> AppResult<ProjectManifest> {
        let mut manifest = self.open(project_id)?;
        self.canvas_store(project_id).delete(canvas_id)?;
        manifest.remove_canvas(canvas_id, now_secs());
        self.write_manifest(&manifest)?;
        Ok(manifest)
    }

    /// Store bytes under their SHA-256 hash, using the same hashing rule as
    /// `pg_model::AssetStore`. Returns a reference that can live in a canvas.
    pub fn put_asset(
        &self,
        project_id: ProjectId,
        mime: impl AsRef<str>,
        bytes: &[u8],
    ) -> AppResult<AssetRef> {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(bytes);
        let hash: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let dir = self.asset_dir(project_id);
        fs::create_dir_all(&dir).map_err(|e| error::io_at(&dir, e))?;
        let path = dir.join(&hash);
        if !path.exists() {
            let tmp = dir.join(format!("{hash}.tmp"));
            fs::write(&tmp, bytes).map_err(|e| error::io_at(&tmp, e))?;
            fs::rename(&tmp, &path).map_err(|e| error::io_at(&tmp, e))?;
        }
        Ok(AssetRef {
            hash,
            mime: mime.as_ref().to_string(),
        })
    }

    pub fn get_asset(&self, project_id: ProjectId, reference: &AssetRef) -> AppResult<Vec<u8>> {
        let path = self.asset_dir(project_id).join(&reference.hash);
        fs::read(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                error::not_found("asset not found")
                    .with_source(e)
                    .with_field("hash", &reference.hash)
            } else {
                error::io_at(&path, e)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{ActorId, DocumentId};

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "graphite-project-{}-{name}-{}",
            std::process::id(),
            ProjectId::new()
        ));
        let _ = fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn project_round_trip_with_canvas_and_asset() {
        let root = temp_root("roundtrip");
        let mut store = ProjectStore::new(&root);
        let project = store.create("漫剧一").unwrap();

        let mut doc = Document::new(DocumentId::new());
        doc.set_local_actor(ActorId::from_u128(1));
        let manifest = store.add_canvas(project.id, &doc).unwrap();
        assert_eq!(manifest.canvas_ids.len(), 1);

        let loaded = store
            .load_canvas(project.id, manifest.canvas_ids[0])
            .unwrap();
        assert_eq!(loaded.id, doc.id);

        let reference = store.put_asset(project.id, "image/png", b"bytes").unwrap();
        assert_eq!(store.get_asset(project.id, &reference).unwrap(), b"bytes");
        assert_eq!(store.open(project.id).unwrap().name, "漫剧一");
        assert_eq!(store.list().unwrap().len(), 1);

        let _ = fs::remove_dir_all(&root);
    }
}
