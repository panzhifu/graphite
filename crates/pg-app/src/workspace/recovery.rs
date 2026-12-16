use super::{AppState, Context, Dialog, Window, Workspace, operations::canvas_path};
use pg_model::{Document, DocumentId, ProjectId};
use pg_storage::{AutosaveStore, RecoveryEntry, RecoveryReadError};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) struct Snapshot {
    pub(super) source: PathBuf,
    root: PathBuf,
    entry: RecoveryEntry,
    document: Document,
}

struct SavedCopy {
    path: PathBuf,
    revealed: bool,
}

impl Snapshot {
    fn load(
        store: AutosaveStore,
        project: ProjectId,
        canvas: DocumentId,
        source: PathBuf,
    ) -> Result<Self, String> {
        let (entry, document) = store
            .preview_recovery(project, canvas)
            .map_err(|error| {
                log::warn!("Recovery preview for canvas {canvas} failed: {error}");
                let ui = crate::i18n::ui();
                match error {
                    RecoveryReadError::Read(_) => ui.snapshot_read_failed,
                    RecoveryReadError::InvalidSnapshot(_) | RecoveryReadError::CanvasIdMismatch => {
                        ui.snapshot_invalid
                    }
                }
            })?
            .ok_or(crate::i18n::ui().snapshot_missing)?;
        Ok(Self {
            entry,
            document,
            source,
            root: store.root().to_owned(),
        })
    }

    fn directory(&self) -> &Path {
        self.source.parent().unwrap_or(Path::new(""))
    }

    pub(super) fn name(&self, state: &AppState) -> String {
        let base = self
            .source
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        state.catalog.unique_name(
            self.directory(),
            &format!("{base} {}", crate::i18n::ui().copy_suffix),
        )
    }

    pub(super) fn summary(&self) -> String {
        let ui = crate::i18n::ui();
        let age = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .saturating_sub(self.entry.saved_at);
        let time = match age {
            0..=59 => ui.just_now.to_owned(),
            60..=3599 => format!("{} {}", age / 60, ui.minutes_ago),
            3600..=86399 => format!("{} {}", age / 3600, ui.hours_ago),
            _ => format!("{} {}", age / 86400, ui.days_ago),
        };
        let (nodes, _) = crate::i18n::current().counts(self.document.nodes().len(), 0);
        format!(
            "{time} · {nodes} · {:.1} KiB",
            self.entry.bytes as f64 / 1024.
        )
    }

    fn save_copy(&self, state: &mut AppState, name: &str) -> Result<SavedCopy, String> {
        if state.show_welcome
            || state.project_id != Some(self.entry.project)
            || state.document.id != self.entry.canvas
            || state.recovery_store().root() != self.root
        {
            return Err(crate::i18n::ui().open_canvas_first.into());
        }
        let path = canvas_path(self.directory(), name)?;
        let copy = state
            .project_store
            .copy_canvas_as(self.entry.project, &self.document, &path)
            .map_err(|error| {
                log::warn!(
                    "Could not save recovery copy at {}: {error}",
                    path.display()
                );
                crate::i18n::ui().snapshot_save_failed
            })?;
        let revealed = match state.refresh_project() {
            Ok(()) => {
                state.catalog.reveal(copy.id);
                true
            }
            Err(error) => {
                log::warn!(
                    "Saved recovery copy at {} but could not refresh: {error}",
                    path.display()
                );
                false
            }
        };
        Ok(SavedCopy { path, revealed })
    }
}

impl Workspace {
    pub(crate) fn preview_snapshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(project) = state.project_id else {
            return;
        };
        let canvas = state.document.id;
        let store = state.recovery_store();
        let target = self.state.clone();
        let source = state
            .catalog
            .files
            .get(&canvas)
            .cloned()
            .ok_or_else(|| crate::i18n::ui().open_canvas_first.to_owned());
        let task = cx
            .background_executor()
            .spawn(async move { Snapshot::load(store, project, canvas, source?) });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, move |w, window, cx| {
                let state = w.state.read(cx);
                if w.form.is_some()
                    || target != w.state
                    || state.show_welcome
                    || state.document.id != canvas
                    || state.project_id != Some(project)
                {
                    return;
                }
                match result {
                    Ok(snapshot) => w.dialog(Dialog::Recovery(snapshot.into()), window, cx),
                    Err(error) => {
                        w.error = Some(error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn recover_copy(
        &mut self,
        snapshot: &Snapshot,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.state.update(cx, |state, ctx| {
            let result = snapshot.save_copy(state, name);
            ctx.notify();
            result
        });
        match result {
            Ok(copy) => {
                self.cancel_modal(window, cx);
                let path = format!("canvases/{}", copy.path.display());
                self.info = Some(if copy.revealed {
                    format!("✓ {path}")
                } else {
                    crate::i18n::ui()
                        .snapshot_copy_refresh_failed
                        .replace("{path}", &path)
                });
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::tests::test_state;
    use pg_model::Point2D;
    use std::fs;

    fn preview(s: &AppState) -> Result<Snapshot, String> {
        Snapshot::load(
            s.recovery_store(),
            s.project_id.unwrap(),
            s.document.id,
            s.catalog.files[&s.document.id].clone(),
        )
    }

    #[test]
    fn preview_reports_localized_missing_invalid_and_unreadable_snapshots() {
        let mut state = test_state();
        state.create_project("preview-errors").unwrap();
        let project = state.project_id.unwrap();
        let id = state.document.id;
        let store = state.recovery_store();
        let path = store
            .root()
            .join(project.to_string())
            .join(format!("{id}.graphite"));
        let ui = crate::i18n::ui();
        assert_eq!(preview(&state).err().unwrap(), ui.snapshot_missing);

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"broken").unwrap();
        assert_eq!(preview(&state).err().unwrap(), ui.snapshot_invalid);
        assert_eq!(fs::read(&path).unwrap(), b"broken");

        let other = Document::new(DocumentId::new()).to_binary().unwrap();
        fs::write(&path, &other).unwrap();
        assert_eq!(preview(&state).err().unwrap(), ui.snapshot_invalid);
        assert_eq!(fs::read(&path).unwrap(), other);

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(preview(&state).err().unwrap(), ui.snapshot_read_failed);
    }

    #[test]
    fn restore_preserves_original_unsaved_edits_and_preview() {
        let mut state = test_state();
        state.create_project("restore").unwrap();
        let project = state.project_id.unwrap();
        let id = state.document.id;
        let count = state.document.nodes().len();
        state.create_default_shape_at(Point2D::ORIGIN);
        let store = state.recovery_store();
        store.save_recovery(project, id, &state.document).unwrap();
        let snapshot = preview(&state).unwrap();
        state.create_default_shape_at(Point2D::ORIGIN);
        store.save_recovery(project, id, &state.document).unwrap();
        let saved = snapshot.save_copy(&mut state, "Recovered").unwrap();
        assert!(saved.revealed);
        let copy = state.catalog.id_for(&saved.path).unwrap();
        assert_ne!(id, copy);
        assert_eq!(state.document.id, id);
        assert!(state.dirty);
        assert_eq!(state.document.nodes().len(), count + 2);
        assert_eq!(
            state
                .project_store
                .load_canvas(project, id)
                .unwrap()
                .nodes()
                .len(),
            count
        );
        assert_eq!(
            state
                .project_store
                .load_canvas(project, copy)
                .unwrap()
                .nodes()
                .len(),
            count + 1
        );
        assert_eq!(
            store.load_recovery(project, id).unwrap().nodes().len(),
            count + 2
        );
        assert!(snapshot.save_copy(&mut state, "../other").is_err());
        state.open_canvas(copy).unwrap();
        assert!(snapshot.save_copy(&mut state, "wrong-target").is_err());
        assert_eq!(state.catalog.files.len(), 2);
    }

    #[test]
    fn save_failure_preserves_original_and_unsaved_edits_and_allows_retry() {
        let mut state = test_state();
        state.create_project("save-failure").unwrap();
        let project = state.project_id.unwrap();
        let id = state.document.id;
        let original_path = state
            .project_store
            .folder_root()
            .unwrap()
            .join(pg_storage::CANVAS_DIR)
            .join(&state.catalog.files[&id]);
        let original = fs::read(&original_path).unwrap();
        state.create_default_shape_at(Point2D::ORIGIN);
        let unsaved = state.document.to_binary().unwrap();
        let store = state.recovery_store();
        store.save_recovery(project, id, &state.document).unwrap();
        let snapshot = preview(&state).unwrap();
        let original_name = original_path.file_stem().unwrap().to_str().unwrap();

        assert_eq!(
            snapshot.save_copy(&mut state, original_name).err().unwrap(),
            crate::i18n::ui().snapshot_save_failed
        );
        assert_eq!(fs::read(&original_path).unwrap(), original);
        assert!(state.dirty);
        assert_eq!(state.document.to_binary().unwrap(), unsaved);
        assert_eq!(
            store
                .load_recovery(project, id)
                .unwrap()
                .to_binary()
                .unwrap(),
            unsaved
        );
        assert_eq!(state.catalog.files.len(), 1);

        assert!(
            snapshot
                .save_copy(&mut state, "Recovered")
                .unwrap()
                .revealed
        );
        assert_eq!(fs::read(&original_path).unwrap(), original);
    }

    #[test]
    fn saved_copy_survives_file_tree_refresh_failure() {
        let mut state = test_state();
        state.create_project("refresh-failure").unwrap();
        let project = state.project_id.unwrap();
        let id = state.document.id;
        state.create_default_shape_at(Point2D::ORIGIN);
        state
            .recovery_store()
            .save_recovery(project, id, &state.document)
            .unwrap();
        let snapshot = preview(&state).unwrap();
        let root = state.project_store.folder_root().unwrap().to_owned();
        fs::remove_dir(root.join("exports")).unwrap();

        let saved = snapshot.save_copy(&mut state, "Recovered").unwrap();
        assert!(!saved.revealed);
        let copy = pg_storage::SqliteProjectStore::read_canvas_file(
            &root.join(pg_storage::CANVAS_DIR).join(&saved.path),
        )
        .unwrap();
        assert_ne!(copy.id, id);
        assert_eq!(copy.nodes().len(), state.document.nodes().len());
        assert_eq!(state.document.id, id);
        assert!(state.dirty);
    }
}
