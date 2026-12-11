use std::path::{Path, PathBuf};

use gpui_kit::*;
use pg_geometry::Vector2D;
use pg_log::safe_path;
use pg_runtime::CanvasCommand;
use pg_shortcuts::{
    CloseTab, NewTab, NextTab, OpenProject, PreviousTab, Redo, ResetCamera, SaveProject,
    SaveProjectAs, Undo, ZoomToFit,
};
use pg_storage::{CameraState, load_project, save_project};

use crate::app_state::{ARROW_MOVE_STEP, AppState};
use crate::workspace::DocumentState;

impl AppState {
    pub(crate) fn move_selected_node(&mut self, delta: Vector2D, cx: &mut Context<Self>) {
        let doc = self.active_doc();
        if doc.editing_node.is_some() || doc.edge_draft.is_some() || doc.eraser.pressed {
            return;
        }
        let Some(id) = doc.selected_node else {
            return;
        };
        let Some(node) = self.runtime.node(id) else {
            return;
        };
        let from = node.position;
        let to = from.translate(delta);
        let _ = self.execute_for_active(CanvasCommand::MoveNode { id, to });
        cx.notify();
    }

    pub(crate) fn move_node_up_action(
        &mut self,
        _: &pg_shortcuts::MoveNodeUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(0.0, -ARROW_MOVE_STEP), cx);
    }

    pub(crate) fn move_node_down_action(
        &mut self,
        _: &pg_shortcuts::MoveNodeDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(0.0, ARROW_MOVE_STEP), cx);
    }

    pub(crate) fn move_node_left_action(
        &mut self,
        _: &pg_shortcuts::MoveNodeLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(-ARROW_MOVE_STEP, 0.0), cx);
    }

    pub(crate) fn move_node_right_action(
        &mut self,
        _: &pg_shortcuts::MoveNodeRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(ARROW_MOVE_STEP, 0.0), cx);
    }

    pub(crate) fn camera_state(&self) -> CameraState {
        CameraState {
            location: self.runtime.camera().location(),
            scale: self.runtime.camera().scale(),
        }
    }

    pub(crate) fn save_to_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match save_project(path, self.runtime.graph(), self.camera_state()) {
            Ok(()) => {
                self.active_doc_mut().set_title_from_path(path);
                self.runtime.mark_saved();
                log::info!(target: "pg_app", "project saved; path={}", safe_path(path));
            }
            Err(error) => log::error!(
                target: "pg_app",
                "failed to save project; path={} error={error}",
                safe_path(path)
            ),
        }
        cx.notify();
    }

    pub(crate) fn open_project_at_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match load_project(path) {
            Ok(project) => {
                let id = self.next_tab_id;
                self.next_tab_id += 1;
                let runtime_id = self.runtime.create_document(self.config.history_limit);
                self.runtime.bind_document(id, runtime_id);
                let nodes = project.graph.nodes().cloned().collect();
                let edges = project.graph.edges().cloned().collect();
                let _ = self.runtime.load_graph(nodes, edges);
                self.runtime
                    .restore_camera(project.camera.location, project.camera.scale);
                self.runtime.mark_saved();

                let mut doc = DocumentState::new(id, self.config.language);
                doc.set_title_from_path(path);
                self.documents.push(doc);
                self.active_tab = self.documents.len() - 1;
                let dock = self.file_dock.clone();
                dock.update(cx, |dock, cx| dock.set_root(path, cx));
                log::info!(target: "pg_app", "project opened; path={}", safe_path(path));
            }
            Err(error) => log::error!(
                target: "pg_app",
                "failed to load project; path={} error={error}",
                safe_path(path)
            ),
        }
        cx.notify();
    }

    pub(crate) fn save_project_action(
        &mut self,
        _: &SaveProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.active_doc().current_path.clone() {
            self.save_to_path(&path, cx);
            return;
        }
        self.save_project_as_action(&SaveProjectAs, window, cx);
    }

    pub(crate) fn save_project_as_action(
        &mut self,
        _: &SaveProjectAs,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let receiver = cx.prompt_for_new_path(&directory, Some("untitled.pg.json"));

        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(path))) => {
                if let Some(view) = this.upgrade() {
                    view.update(cx, |state, cx| state.save_to_path(&path, cx));
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => eprintln!("save dialog error: {error}"),
            Err(error) => eprintln!("save dialog channel error: {error}"),
        })
        .detach();
    }

    pub(crate) fn open_project_action(
        &mut self,
        _: &OpenProject,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open Graphite Project".into()),
        });

        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(path) = paths.drain(..).next()
                    && let Some(view) = this.upgrade()
                {
                    view.update(cx, |state, cx| state.open_project_at_path(&path, cx));
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => eprintln!("open dialog error: {error}"),
            Err(error) => eprintln!("open dialog channel error: {error}"),
        })
        .detach();
    }

    pub(crate) fn new_tab_action(
        &mut self,
        _: &NewTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_active_edit(window, cx);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let runtime_id = self.runtime.create_document(self.config.history_limit);
        let doc = DocumentState::new(id, self.config.language);
        self.documents.push(doc);
        self.active_tab = self.documents.len() - 1;
        self.runtime.bind_document(id, runtime_id);
        cx.notify();
    }

    pub(crate) fn close_tab_action(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tab(self.active_tab, window, cx);
    }

    pub(crate) fn next_tab_action(
        &mut self,
        _: &NextTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_active_edit(window, cx);
        self.active_tab = (self.active_tab + 1) % self.documents.len();
        self.runtime.set_active_tab(self.active_doc().id);
        cx.notify();
    }

    pub(crate) fn previous_tab_action(
        &mut self,
        _: &PreviousTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_active_edit(window, cx);
        self.active_tab = self
            .active_tab
            .checked_sub(1)
            .unwrap_or(self.documents.len() - 1);
        self.runtime.set_active_tab(self.active_doc().id);
        cx.notify();
    }

    pub(crate) fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.documents.len() || index == self.active_tab {
            return;
        }
        self.commit_active_edit(window, cx);
        self.active_tab = index;
        let tab_id = self.documents[index].id;
        self.runtime.set_active_tab(tab_id);
        cx.notify();
    }

    pub(crate) fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.documents.len() {
            return;
        }

        if index == self.active_tab {
            self.commit_active_edit(window, cx);
        }

        let removed = self.documents.remove(index);
        self.runtime.remove_document(removed.id);

        if self.documents.is_empty() {
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            let runtime_id = self.runtime.create_document(self.config.history_limit);
            let doc = DocumentState::new(id, self.config.language);
            self.documents.push(doc);
            self.active_tab = 0;
            self.runtime.bind_document(id, runtime_id);
        } else {
            self.active_tab = self.active_tab.min(self.documents.len() - 1);
            self.runtime.set_active_tab(self.active_doc().id);
        }
        cx.notify();
    }

    pub(crate) fn reset_camera_action(
        &mut self,
        _: &ResetCamera,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.runtime.reset_camera();
        cx.notify();
    }

    pub(crate) fn zoom_to_fit_action(
        &mut self,
        _: &ZoomToFit,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.runtime.bounding_rect() {
            Some(_) => self.runtime.zoom_to_fit(),
            None => self.runtime.reset_camera(),
        }
        cx.notify();
    }

    pub(crate) fn undo_action(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_doc().editing_node.is_some() {
            return;
        }
        let _ = self.runtime.undo();
        self.sanitize_after_history();
        cx.notify();
    }

    pub(crate) fn redo_action(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_doc().editing_node.is_some() {
            return;
        }
        let _ = self.runtime.redo();
        self.sanitize_after_history();
        cx.notify();
    }
}
