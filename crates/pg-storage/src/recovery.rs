//! Crash-recovery snapshots.
//!
//! Autosave writes a dedicated `.graphite` snapshot under `recovery/`, never
//! to the canonical canvas file or its `.tmp` staging file. Snapshots are
//! validated on load and can be listed/cleared independently.

use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    error,
    sqlite_store::folder::paths::{prepare_file, regular_entry},
};
use pg_error::{AppError, AppResult, ErrorCode};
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
    pub fn publish(self) -> AppResult<RecoveryEntry> {
        regular_entry(&self.target)?;
        self.temp
            .persist(&self.target)
            .map_err(|e| error::io_at(&self.target, e.error))?;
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

    fn path_for(&self, project: ProjectId, canvas: DocumentId) -> AppResult<PathBuf> {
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
    ) -> AppResult<RecoveryEntry> {
        if document.id != canvas {
            return Err(
                AppError::new(ErrorCode::InvalidArgument, "recovery canvas ID mismatch")
                    .with_field("canvas", canvas.to_string())
                    .with_field("document", document.id.to_string()),
            );
        }
        self.prepare(project, document)?.publish()
    }

    /// Write and sync off the UI thread. The caller decides whether this
    /// snapshot is still needed before replacing an existing recovery file.
    pub fn prepare(&self, project: ProjectId, document: &Document) -> AppResult<PendingSnapshot> {
        let canvas = document.id;
        let target = self.path_for(project, canvas)?;
        let directory = self.root.join(project.to_string());
        fs::create_dir_all(&directory).map_err(|e| error::io_at(&directory, e))?;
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
    pub fn load_recovery(&self, project: ProjectId, canvas: DocumentId) -> AppResult<Document> {
        self.preview_recovery(project, canvas)?
            .map(|(_, doc)| doc)
            .ok_or_else(|| {
                error::not_found("recovery snapshot not found")
                    .with_field("canvas", canvas.to_string())
            })
    }

    /// Keep the preview metadata and contents tied to the same file even
    /// if autosave replaces the snapshot during the read.
    pub fn preview_recovery(
        &self,
        project: ProjectId,
        canvas: DocumentId,
    ) -> AppResult<Option<(RecoveryEntry, Document)>> {
        let path = self.path_for(project, canvas)?;
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(error::io_at(&path, e)),
        };
        let metadata = file.metadata().map_err(|e| error::io_at(&path, e))?;
        if !metadata.is_file() {
            return Err(
                AppError::new(ErrorCode::StorageIoError, "not a regular file")
                    .with_field("path", path.display().to_string()),
            );
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|e| error::io_at(&path, e))?;
        let document = Document::from_bytes(&bytes)?;
        if document.id != canvas {
            return Err(AppError::new(
                ErrorCode::ProjectCorrupted,
                "recovery snapshot canvas ID mismatch",
            )
            .with_field("expected_canvas", canvas.to_string())
            .with_field("actual_canvas", document.id.to_string()));
        }
        Ok(Some((
            RecoveryEntry::from_metadata(project, canvas, metadata),
            document,
        )))
    }

    /// List all valid recovery snapshots with their timestamps.
    pub fn list_recovery(&self) -> AppResult<Vec<RecoveryEntry>> {
        regular_entry(&self.root)?;
        let projects = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error::io_at(&self.root, error)),
        };
        let mut result = Vec::new();
        for project_dir in projects {
            let project_dir = project_dir.map_err(|e| error::io_at(&self.root, e))?;
            let Ok(project) = ProjectId::parse(
                project_dir
                    .file_name()
                    .to_string_lossy()
                    .trim_end_matches(".graphite"),
            ) else {
                continue;
            };
            regular_entry(&project_dir.path())?;
            let files = fs::read_dir(project_dir.path())
                .map_err(|e| error::io_at(&project_dir.path(), e))?;
            for file in files {
                let file = file.map_err(|e| error::io_at(&project_dir.path(), e))?;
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
                let metadata = file.metadata().map_err(|e| error::io_at(&path, e))?;
                result.push(RecoveryEntry::from_metadata(project, canvas, metadata));
            }
        }
        result.sort_by_key(|entry| (entry.project.to_string(), entry.canvas.to_string()));
        Ok(result)
    }

    /// Remove a recovery snapshot after the user saved or discarded it.
    pub fn clear_recovery(&self, project: ProjectId, canvas: DocumentId) -> AppResult<()> {
        let path = self.path_for(project, canvas)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error::io_at(&path, error)),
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
    fn preview_distinguishes_missing_invalid_mismatched_and_unreadable_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let store = AutosaveStore::new(root.path());
        let project = ProjectId::new();
        let canvas = DocumentId::new();
        assert!(store.preview_recovery(project, canvas).unwrap().is_none());
        let path = store.path_for(project, canvas).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"not a graphite snapshot").unwrap();
        assert_eq!(
            store.preview_recovery(project, canvas).unwrap_err().code,
            ErrorCode::ProjectCorrupted
        );

        fs::write(&path, document().to_binary().unwrap()).unwrap();
        assert_eq!(
            store.preview_recovery(project, canvas).unwrap_err().code,
            ErrorCode::ProjectCorrupted
        );

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(
            store.preview_recovery(project, canvas).unwrap_err().code,
            ErrorCode::StorageIoError
        );
    }
}
