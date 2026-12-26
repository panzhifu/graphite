use super::{SqliteProjectStore, now_secs};
use crate::{CanvasFile, error};
use pg_error::{AppError, AppResult};
use pg_model::{BINARY_VERSION, Document, DocumentId, DocumentSnapshot, ProjectId};
use rusqlite::params;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap, fs, path::Path, rc::Rc};

pub(super) type Revisions = Rc<RefCell<BTreeMap<(ProjectId, DocumentId), Revision>>>;

#[derive(Debug, Clone, Copy)]
pub(super) enum Revision {
    Ready([u8; 32]),
    PendingRepair([u8; 32]),
}

fn before_replace(stage: &'static str) -> impl FnOnce(AppError) -> AppError {
    move |err| {
        err.with_field("operation", "canvas.save")
            .with_field("stage", stage)
            .with_field("effect", "file_unchanged")
            .with_field("retry", "verify_target")
    }
}

impl SqliteProjectStore {
    pub(super) fn observe_canvas(&self, project: ProjectId, id: DocumentId, bytes: &[u8]) {
        let mut revisions = self.revisions.borrow_mut();
        if !matches!(
            revisions.get(&(project, id)),
            Some(Revision::PendingRepair(_))
        ) {
            revisions.insert((project, id), Revision::Ready(Sha256::digest(bytes).into()));
        }
    }

    /// After a file_replaced error, keep this exact document for index repair.
    /// Clones share the most recent successful load or save for each canvas.
    pub fn save_canvas(&self, project: ProjectId, document: &Document) -> AppResult<()> {
        let path = self
            .registered_canvas_path(project, document.id)
            .map_err(before_replace("verify_target"))?;
        let (current, mut file) =
            CanvasFile::open(&path).map_err(before_replace("verify_target"))?;
        let key = (project, document.id);
        let observed = self.revisions.borrow().get(&key).copied();
        if matches!(observed, Some(Revision::PendingRepair(_))) {
            return Err(before_replace("verify_target")(error::stale(
                "Canvas index repair is pending",
            ))
            .with_field("retry", "repair_index"));
        }
        if current.id != document.id
            || matches!(observed, Some(Revision::Ready(expected)) if file.revision() != expected)
        {
            return Err(before_replace("verify_target")(error::stale(
                "Canvas identity or content changed on disk",
            )));
        }
        drop(current);
        let bytes = document.to_binary().map_err(before_replace("encode"))?;
        let tx = self
            .connection()
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting canvas save", e))
            .map_err(before_replace("index_update"))?;
        self.update_canvas_row(project, document, bytes.len())
            .map_err(before_replace("index_update"))?;
        if self.folder_project.is_some() {
            self.persist_assets(project, document)
                .map_err(before_replace("assets"))?;
            self.index_asset_links(project, document)
                .map_err(before_replace("index_update"))?;
        }
        file.replace(&bytes)
            .map_err(before_replace("file_replace"))?;
        tx.commit().map_err(|e| {
            self.revisions
                .borrow_mut()
                .insert(key, Revision::PendingRepair(file.revision()));
            error::sqlite("committing canvas save", e)
                .with_field("operation", "canvas.save")
                .with_field("stage", "index_commit")
                .with_field("effect", "file_replaced")
                .with_field("retry", "repair_index")
        })?;
        self.revisions
            .borrow_mut()
            .insert(key, Revision::Ready(file.revision()));
        Ok(())
    }

    /// Repair only an existing registration whose entire snapshot still matches.
    /// Neither the canvas nor its asset files are created or overwritten.
    pub fn repair_canvas_index(&self, project: ProjectId, saved: &Document) -> AppResult<()> {
        self.repair_index(project, saved).map_err(|e| {
            e.with_field("operation", "canvas.repair_index")
                .with_field("stage", "index_repair")
                .with_field("effect", "file_unchanged")
                .with_field("retry", "verify_target")
        })
    }

    fn repair_index(&self, project: ProjectId, saved: &Document) -> AppResult<()> {
        let expected = saved.to_binary()?;
        let key = (project, saved.id);
        let revision: [u8; 32] = Sha256::digest(&expected).into();
        if let Some(Revision::PendingRepair(published)) = self.revisions.borrow().get(&key)
            && *published != revision
        {
            return Err(error::stale(
                "Repair requires the originally published snapshot",
            ));
        }
        let tx = self
            .connection()
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting index repair", e))?;
        let path = self.registered_canvas_path(project, saved.id)?;
        let _guard = crate::canvas_file::lock_target(&path)?;
        verify_snapshot(&path, &expected)?;
        self.update_canvas_row(project, saved, expected.len())?;
        if self.folder_project.is_some() {
            self.reindex_existing_assets(project, saved)?;
            self.index_asset_links(project, saved)?;
        }
        self.verify_canvas_index(project, saved, expected.len())?;
        verify_snapshot(&path, &expected)?;
        tx.commit()
            .map_err(|e| error::sqlite("committing index repair", e))?;
        self.revisions
            .borrow_mut()
            .insert(key, Revision::Ready(revision));
        Ok(())
    }

    fn update_canvas_row(
        &self,
        project: ProjectId,
        document: &Document,
        size: usize,
    ) -> AppResult<()> {
        let updated = self.connection().execute(
            "UPDATE canvases SET snapshot_format_version=?3, binary_version=?4, document_schema_version=?5,
             byte_size=?6, updated_at=?7 WHERE project_id=?1 AND canvas_id=?2 AND deleted_at IS NULL",
            params![
                project.to_string(),
                document.id.to_string(),
                DocumentSnapshot::FORMAT_VERSION,
                BINARY_VERSION,
                document.schema_version,
                size as i64,
                now_secs() as i64
            ]
        ).map_err(|e| error::sqlite("updating canvas row", e))?;
        if updated != 1 {
            return Err(error::not_found(format!(
                "canvas {} is not registered in project {project}",
                document.id
            )));
        }
        Ok(())
    }

    fn verify_canvas_index(
        &self,
        project: ProjectId,
        saved: &Document,
        size: usize,
    ) -> AppResult<()> {
        let keys = params![project.to_string(), saved.id.to_string()];
        let row: (u32, u32, u32, i64) = self
            .connection()
            .query_row(
                "SELECT snapshot_format_version,binary_version,document_schema_version,byte_size
             FROM canvases WHERE project_id=?1 AND canvas_id=?2 AND deleted_at IS NULL",
                keys,
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(|e| error::sqlite("verifying canvas metadata", e))?;
        if row
            != (
                DocumentSnapshot::FORMAT_VERSION,
                BINARY_VERSION,
                saved.schema_version,
                size as i64,
            )
        {
            return Err(error::corrupt("Canvas metadata verification failed"));
        }
        if self.folder_project.is_some() {
            let mut stmt = self.connection().prepare(
                "SELECT hash FROM canvas_assets WHERE project_id=?1 AND canvas_id=?2 ORDER BY hash",
            ).map_err(|e| error::sqlite("reading asset links", e))?;
            let links = stmt
                .query_map(keys, |row| row.get::<_, String>(0))
                .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
                .map_err(|e| error::sqlite("verifying asset links", e))?;
            if links != saved.assets().hashes() {
                return Err(error::corrupt("Canvas asset link verification failed"));
            }
        }
        Ok(())
    }
}

fn verify_snapshot(path: &Path, expected: &[u8]) -> AppResult<()> {
    let bytes = fs::read(path).map_err(|e| error::io_at(path, e))?;
    if bytes != expected {
        return Err(error::stale("Saved snapshot changed before index repair"));
    }
    Ok(())
}
