use super::{AppState, Context, Dialog, Window, Workspace, operations::canvas_path};
use pg_model::{Document, DocumentId, ProjectId};
use pg_storage::{AutosaveStore, RecoveryEntry};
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

impl Snapshot {
    fn load(
        store: AutosaveStore,
        project: ProjectId,
        canvas: DocumentId,
        source: PathBuf,
    ) -> Result<Self, String> {
        let (entry, document) = store
            .preview_recovery(project, canvas)?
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

    fn save_copy(&self, state: &mut AppState, name: &str) -> Result<PathBuf, String> {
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
            .copy_canvas_as(self.entry.project, &self.document, &path)?;
        state.refresh_project()?;
        state.catalog.reveal(copy.id);
        Ok(path)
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
            Ok(path) => {
                self.cancel_modal(window, cx);
                self.info = Some(format!("✓ canvases/{}", path.display()));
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

    fn preview(s: &AppState) -> Result<Snapshot, String> {
        Snapshot::load(
            s.recovery_store(),
            s.project_id.unwrap(),
            s.document.id,
            s.catalog.files[&s.document.id].clone(),
        )
    }

    #[test]
    fn restore_preserves_original_unsaved_edits_and_preview() {
        let mut state = test_state();
        state.create_project("restore").unwrap();
        let project = state.project_id.unwrap();
        let id = state.document.id;
        let count = state.document.nodes().len();
        assert!(preview(&state).is_err());
        state.create_default_shape_at(Point2D::ORIGIN);
        let store = state.recovery_store();
        store.save_recovery(project, id, &state.document).unwrap();
        let snapshot = preview(&state).unwrap();
        state.create_default_shape_at(Point2D::ORIGIN);
        store.save_recovery(project, id, &state.document).unwrap();
        let path = snapshot.save_copy(&mut state, "Recovered").unwrap();
        let copy = state.catalog.id_for(&path).unwrap();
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
        assert!(snapshot.save_copy(&mut state, "Recovered").is_err());
        assert!(snapshot.save_copy(&mut state, "../other").is_err());
        state.open_canvas(copy).unwrap();
        assert!(snapshot.save_copy(&mut state, "wrong-target").is_err());
        assert_eq!(state.catalog.files.len(), 2);
    }
}
