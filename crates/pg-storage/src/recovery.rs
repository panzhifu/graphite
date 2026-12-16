//! Crash-recovery snapshots.
//!
//! Autosave writes a dedicated `.graphite` snapshot under `recovery/`, never
//! to the canonical canvas file or its `.tmp` staging file. Snapshots are
//! validated on load and can be listed/cleared independently.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::sqlite_store::folder::paths::{prepare_file, regular_entry};
use pg_model::{Document, DocumentId, ProjectId};

/// A recovery snapshot and its write time (seconds since Unix epoch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryEntry {
    pub project: ProjectId,
    pub canvas: DocumentId,
    pub saved_at: u64,
    pub bytes: u64,
}

impl RecoveryEntry {
    fn from_metadata(project: ProjectId, canvas: DocumentId, metadata: fs::Metadata) -> Self {
        Self {
            project,
            canvas,
            saved_at: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or_default(),
            bytes: metadata.len(),
        }
    }
}

/// File-backed autosave store rooted at `<root>/recovery`.
#[derive(Debug, Clone)]
pub struct AutosaveStore {
    root: PathBuf,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub struct PendingSnapshot {
    temp: tempfile::NamedTempFile,
    target: PathBuf,
    entry: RecoveryEntry,
}
impl PendingSnapshot {
    pub fn publish(self) -> Result<RecoveryEntry, String> {
        regular_entry(&self.target)?;
        self.temp.persist(self.target).map_err(|e| e.to_string())?;
        Ok(self.entry)
    }
}

impl AutosaveStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path_for(&self, project: ProjectId, canvas: DocumentId) -> Result<PathBuf, String> {
        regular_entry(&self.root)?;
        let directory = self.root.join(project.to_string());
        regular_entry(&directory)?;
        let target = directory.join(format!("{canvas}.graphite"));
        regular_entry(&target)?;
        Ok(target)
    }

    /// Write a durable recovery snapshot atomically.
    pub fn save_recovery(
        &self,
        project: ProjectId,
        canvas: DocumentId,
        document: &Document,
    ) -> Result<RecoveryEntry, String> {
        if document.id != canvas {
            return Err("Recovery canvas ID mismatch".into());
        }
        self.prepare(project, document)?.publish()
    }

    /// Write and sync off the UI thread. The caller decides whether this
    /// snapshot is still needed before replacing an existing recovery file.
    pub fn prepare(
        &self,
        project: ProjectId,
        document: &Document,
    ) -> Result<PendingSnapshot, String> {
        let canvas = document.id;
        let target = self.path_for(project, canvas)?;
        fs::create_dir_all(self.root.join(project.to_string())).map_err(|e| e.to_string())?;
        let bytes = document.to_binary()?;
        let temp = prepare_file(&target, &bytes)?;
        Ok(PendingSnapshot {
            temp,
            target,
            entry: RecoveryEntry {
                project,
                canvas,
                saved_at: now_secs(),
                bytes: bytes.len() as u64,
            },
        })
    }

    /// Load and validate a recovery snapshot. Corrupt files are rejected.
    pub fn load_recovery(
        &self,
        project: ProjectId,
        canvas: DocumentId,
    ) -> Result<Document, String> {
        self.preview_recovery(project, canvas)?
            .map(|(_, doc)| doc)
            .ok_or_else(|| "recovery snapshot not found".into())
    }

    /// Keep the preview metadata and contents tied to the same file even
    /// if autosave replaces the snapshot during the read.
    pub fn preview_recovery(
        &self,
        project: ProjectId,
        canvas: DocumentId,
    ) -> Result<Option<(RecoveryEntry, Document)>, String> {
        use std::io::Read;
        let mut file = match fs::File::open(self.path_for(project, canvas)?) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        let document = Document::from_bytes(&bytes)?;
        if document.id != canvas {
            return Err("recovery snapshot canvas ID mismatch".into());
        }
        Ok(Some((
            RecoveryEntry::from_metadata(project, canvas, metadata),
            document,
        )))
    }

    /// List all valid recovery snapshots with their timestamps.
    pub fn list_recovery(&self) -> Result<Vec<RecoveryEntry>, String> {
        regular_entry(&self.root)?;
        let projects = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.to_string()),
        };
        let mut result = Vec::new();
        for project_dir in projects {
            let project_dir = project_dir.map_err(|e| e.to_string())?;
            let Ok(project) = ProjectId::parse(
                project_dir
                    .file_name()
                    .to_string_lossy()
                    .trim_end_matches(".graphite"),
            ) else {
                continue;
            };
            regular_entry(&project_dir.path())?;
            let files = fs::read_dir(project_dir.path()).map_err(|e| e.to_string())?;
            for file in files {
                let file = file.map_err(|e| e.to_string())?;
                let path = file.path();
                if path.extension().and_then(|v| v.to_str()) != Some("graphite") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|v| v.to_str()) else {
                    continue;
                };
                let Ok(canvas) = DocumentId::parse(stem) else {
                    continue;
                };
                regular_entry(&path)?;
                let metadata = file.metadata().map_err(|e| e.to_string())?;
                result.push(RecoveryEntry::from_metadata(project, canvas, metadata));
            }
        }
        result.sort_by_key(|entry| (entry.project.to_string(), entry.canvas.to_string()));
        Ok(result)
    }

    /// Remove a recovery snapshot after the user saved or discarded it.
    pub fn clear_recovery(&self, project: ProjectId, canvas: DocumentId) -> Result<(), String> {
        match fs::remove_file(self.path_for(project, canvas)?) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::ActorId;

    fn document() -> Document {
        let mut doc = Document::new(DocumentId::new());
        doc.set_local_actor(ActorId::from_u128(1));
        doc
    }

    #[test]
    fn recovery_round_trip_list_and_clear() {
        let root = std::env::temp_dir().join(format!(
            "graphite-recovery-{}-{}",
            std::process::id(),
            ProjectId::new()
        ));
        let _ = fs::remove_dir_all(&root);
        let store = AutosaveStore::new(&root);
        let project = ProjectId::new();
        let doc = document();
        let entry = store.save_recovery(project, doc.id, &doc).unwrap();
        assert_eq!(entry.project, project);
        assert_eq!(entry.canvas, doc.id);

        assert!(store.save_recovery(project, doc.id, &document()).is_err());
        let loaded = store.load_recovery(project, doc.id).unwrap();
        assert_eq!(loaded.id, doc.id);
        assert_eq!(store.list_recovery().unwrap().len(), 1);

        store.clear_recovery(project, doc.id).unwrap();
        assert!(store.list_recovery().unwrap().is_empty());
        assert!(store.load_recovery(project, doc.id).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_recovery_snapshot_is_rejected() {
        let root = std::env::temp_dir().join(format!(
            "graphite-recovery-corrupt-{}-{}",
            std::process::id(),
            ProjectId::new()
        ));
        let _ = fs::remove_dir_all(&root);
        let store = AutosaveStore::new(&root);
        let project = ProjectId::new();
        let canvas = DocumentId::new();
        fs::create_dir_all(root.join(project.to_string())).unwrap();
        fs::write(
            root.join(project.to_string())
                .join(format!("{canvas}.graphite")),
            b"not a graphite snapshot",
        )
        .unwrap();
        assert!(store.load_recovery(project, canvas).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
