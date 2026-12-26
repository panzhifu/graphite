use super::*;
use crate::ui_error::UiError;
use pg_error::{AppResult, ErrorCode};
use pg_storage::CanvasFile;

impl Workspace {
    pub(crate) fn new_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() {
            return;
        }
        if self.state.read(cx).project_id.is_some() {
            self.dialog(Dialog::Canvas, window, cx);
            return;
        }
        self.sync_all_panes(cx);
        self.state.update(cx, |s, ctx| {
            s.open_scratch_canvas();
            ctx.notify();
        });
        self.present_tabs(window, cx);
    }

    pub(crate) fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() {
            return;
        }
        self.file_request += 1;
        let request = self.file_request;
        let origin = self.state.read(cx).engine.document().id;
        let paths = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = match paths.await {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    cx.background_executor()
                        .spawn(async move { CanvasFile::open(&path) })
                        .await
                }
                Ok(Ok(None)) => return,
                _ => Err(pg_error::AppError::new(
                    ErrorCode::StorageIoError,
                    "File picker failed",
                )),
            };
            let _ = this.update_in(cx, move |w, window, cx| {
                if request != w.file_request || w.form.is_some() {
                    return;
                }
                if w.state.read(cx).engine.document().id != origin {
                    return;
                }
                w.sync_all_panes(cx);
                let opened = w.state.update(cx, |s, ctx| {
                    ctx.notify();
                    s.open_file(result?)
                });
                w.finish_file(opened, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn pick_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_then(window, cx, |_, _, _| {});
    }

    pub(super) fn save_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let s = self.state.read(cx);
        if self.form.is_some() || s.show_welcome || s.tabs.is_empty() {
            return;
        }
        let id = s.engine.document().id;
        let directory = s
            .catalog
            .standalone
            .get(&id)
            .and_then(|f| f.path().parent())
            .unwrap_or(&self.config.workspace.default_directory);
        let prompt = cx.prompt_for_new_path(directory, Some("Canvas.graphite"));
        self.file_request += 1;
        let request = self.file_request;
        cx.spawn_in(window, async move |this, cx| {
            let path = match prompt.await {
                Ok(Ok(Some(mut path))) => {
                    if path.extension().is_none() {
                        path.set_extension("graphite");
                    }
                    Ok(path)
                }
                Ok(Ok(None)) => return,
                _ => Err(pg_error::AppError::new(
                    ErrorCode::StorageIoError,
                    "File picker failed",
                )),
            };
            let _ = this.update_in(cx, move |w, window, cx| {
                if request != w.file_request || w.form.is_some() {
                    return;
                }
                w.sync_all_panes(cx);
                let saved = w.state.update(cx, |s, ctx| {
                    ctx.notify();
                    s.save_file_as(id, &path?)
                });
                w.finish_file(saved, window, cx);
                if w.error.is_none() {
                    done(w, window, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_company_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = crate::company_workbench::workspace_store::CompanyWorkspace::new(
            pg_config::FileConfigStore::default_directory(),
        );
        let prepared = workspace.documents_path().and_then(|path| {
            workspace.open_documents()?;
            Ok(path)
        });
        let opened = prepared.and_then(|path| pg_storage::CanvasFile::open(&path));
        let doc_id = opened.as_ref().ok().map(|(doc, _)| doc.id);
        if let Some(index) = doc_id.and_then(|id| {
            self.state
                .read(cx)
                .tabs
                .iter()
                .position(|tab| tab.document.id == id)
        }) {
            self.sync_all_panes(cx);
            self.state.update(cx, |state, cx| {
                state.switch_tab(index);
                cx.notify();
            });
            self.present_tabs(window, cx);
            return;
        }
        self.sync_all_panes(cx);
        let result = self.state.update(cx, |state, cx| {
            let result = opened.and_then(|pair| state.open_file(pair));
            cx.notify();
            result
        });
        self.finish_file(result, window, cx);
    }

    pub(super) fn finish_file(
        &mut self,
        result: AppResult<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = result.err().map(|e| UiError::local(e.code));
        if self.error.is_none() {
            self.present_tabs(window, cx);
        }
        cx.notify();
    }

    pub(super) fn repair(&mut self, id: pg_model::DocumentId, cx: &mut Context<Self>) {
        self.sync_all_panes(cx);
        let result = self.state.update(cx, |s, ctx| {
            ctx.notify();
            s.repair_index(id)
        });
        self.apply_saved_flags(cx);
        self.info = result
            .is_ok()
            .then(|| crate::i18n::ui().index_repaired.to_owned());
        self.error = result.err().map(|e| UiError::local(e.code));
        cx.notify();
    }
}

impl Action {
    pub(super) fn changes(&self, s: &AppState) -> Vec<(usize, pg_model::DocumentId, u64)> {
        s.dirty_tabs()
            .into_iter()
            .filter(|i| match self {
                Action::Close(indices) => indices.contains(i),
                Action::Trash(path) => s
                    .catalog
                    .files
                    .get(&s.tabs[*i].document.id)
                    .is_some_and(|p| p.starts_with(path)),
                _ => true,
            })
            .map(|i| {
                let doc = s.tab_document(i);
                (i, doc.id, doc.state_version())
            })
            .collect()
    }
}

#[test]
fn confirmation_is_scoped_to_the_original_dirty_tabs_and_versions() {
    let mut s = crate::app_state::tests::test_state();
    s.create_default_shape_at(pg_model::Point2D::ORIGIN);
    s.open_scratch_canvas();
    let action = Action::Open(PathBuf::from("not-opened"));
    let changes = action.changes(&s);
    assert_eq!(changes.len(), 1);
    assert!(Action::Close(vec![1]).changes(&s).is_empty());
    s.switch_tab(0);
    s.create_default_shape_at(pg_model::Point2D::from_f64(400., 0.));
    assert_ne!(changes, action.changes(&s));
    assert_eq!(s.dirty_tabs(), [0]);
}
