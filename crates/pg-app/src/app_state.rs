use std::path::{Path, PathBuf};

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::*;
use pg_camera::Camera;
use pg_config::{AppConfig, Theme};
use pg_geometry::{Point2D, Size2D, Vector2D};
use pg_history::{GraphChange, UndoHistory, create_history};
use pg_model::{DEFAULT_NODE_SIZE, EdgeKind, Graph, Node, NodeId};
use pg_shortcuts::{
    AddNode, CancelInteraction, CreateChildNode, CreateSiblingNode, EditNode, MoveNodeDown,
    MoveNodeLeft, MoveNodeRight, MoveNodeUp, MovementKeys, OpenProject, Redo, ResetCamera,
    SaveProject, SaveProjectAs, ToggleTheme, Undo, ZoomToFit,
};
use pg_storage::{CameraState, load_project, save_project};

use crate::input::pointer_position;

const ARROW_MOVE_STEP: f32 = 16.0;

pub(crate) struct TextEdit {
    pub(crate) node_id: NodeId,
    pub(crate) input: Entity<TextareaState>,
    pub(crate) original_size: Size2D,
    pub(crate) _events: Subscription,
}

fn child_node_position(parent: &Node, child_index: usize) -> Point2D {
    let gap_x = 80.0;
    let step_y = parent.size.height + 24.0;

    Point2D::new(
        parent.position.x + parent.size.width + gap_x,
        parent.position.y + child_index as f32 * step_y,
    )
}

fn text_display_width(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

fn text_node_size(text: &str) -> Size2D {
    let lines: Vec<&str> = text.split('\n').collect();
    let max_width = lines
        .iter()
        .map(|line| text_display_width(line))
        .max()
        .unwrap_or(0);

    let width = (max_width as f32 * 8.0 + 28.0).clamp(DEFAULT_NODE_SIZE.width, 520.0);
    let height = (lines.len() as f32 * 22.0 + 16.0).clamp(DEFAULT_NODE_SIZE.height, 280.0);

    Size2D::new(width, height)
}

pub(crate) struct EraseState {
    pub(crate) pressed: bool,
    pub(crate) armed: bool,
    pub(crate) last_screen: Option<Point2D>,
    pub(crate) last_world: Option<Point2D>,
}

impl EraseState {
    fn new() -> Self {
        Self {
            pressed: false,
            armed: false,
            last_screen: None,
            last_world: None,
        }
    }
}

pub(crate) struct EdgeDraft {
    pub(crate) from: NodeId,
    pub(crate) end: Point2D,
}

pub(crate) struct AppState {
    pub(crate) graph: Graph,
    pub(crate) camera: Camera,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) config: AppConfig,
    pub(crate) config_path: Option<PathBuf>,
    pub(crate) panning: bool,
    pub(crate) last_pointer: Option<Point2D>,
    pub(crate) movement_keys: MovementKeys,
    pub(crate) selected_node: Option<NodeId>,
    pub(crate) dragging_node: Option<(NodeId, Vector2D)>,
    pub(crate) pending_move: Option<(NodeId, Point2D)>,
    pub(crate) editing_node: Option<TextEdit>,
    pub(crate) eraser: EraseState,
    pub(crate) edge_draft: Option<EdgeDraft>,
    pub(crate) history: UndoHistory<GraphChange>,
    pub(crate) current_path: Option<PathBuf>,
}

impl AppState {
    pub(crate) fn new(
        cx: &mut Context<Self>,
        config: AppConfig,
        config_path: Option<PathBuf>,
    ) -> Self {
        Self {
            graph: Graph::new(),
            camera: Camera::new(),
            focus_handle: cx.focus_handle(),
            history: create_history::<GraphChange>().max_undos(config.history_limit),
            config,
            current_path: None,
            config_path,
            panning: false,
            last_pointer: None,
            movement_keys: MovementKeys::new(),
            selected_node: None,
            dragging_node: None,
            pending_move: None,
            editing_node: None,
            eraser: EraseState::new(),
            edge_draft: None,
        }
    }

    pub(crate) fn add_node_at(&mut self, world_position: Point2D) -> NodeId {
        let label = format!("新想法 {}", self.graph.node_count() + 1);
        let id = self.graph.add_text_node(world_position, label);
        if let Some(node) = self.graph.node(id).cloned() {
            self.history.push(GraphChange::AddNode { node });
        }
        self.selected_node = Some(id);
        id
    }

    pub(crate) fn add_node_action(&mut self, _: &AddNode, _: &mut Window, cx: &mut Context<Self>) {
        let viewport = self.camera.viewport_size();
        let center = self
            .camera
            .view_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
        self.add_node_at(center);
        cx.notify();
    }

    pub(crate) fn create_child_node_action(
        &mut self,
        _: &CreateChildNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_node.is_some() {
            return;
        }

        let child_id = if let Some(parent_id) = self.selected_node
            && let Some(parent) = self.graph.node(parent_id).cloned()
        {
            let child_index = self
                .graph
                .edges()
                .filter(|edge| edge.from == parent_id)
                .count();
            let position = child_node_position(&parent, child_index);
            let child_id = self.add_node_at(position);

            if let Ok(edge_id) = self.graph.add_edge(parent_id, child_id, EdgeKind::Line)
                && let Some(edge) = self.graph.edge(edge_id).cloned()
            {
                self.history.push(GraphChange::AddEdge { edge });
            }

            child_id
        } else {
            let viewport = self.camera.viewport_size();
            let center = self
                .camera
                .view_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
            self.add_node_at(center)
        };

        self.selected_node = Some(child_id);
        self.begin_text_edit(child_id, window, cx);
        cx.notify();
    }

    pub(crate) fn create_sibling_node_action(
        &mut self,
        _: &CreateSiblingNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_node.is_some() {
            return;
        }

        let sibling_id = if let Some(selected_id) = self.selected_node
            && let Some(selected_node) = self.graph.node(selected_id).cloned()
        {
            let parent_id = self
                .graph
                .edges()
                .filter(|edge| edge.to == selected_id)
                .min_by_key(|edge| edge.id)
                .map(|edge| edge.from);

            if let Some(parent_id) = parent_id
                && let Some(parent) = self.graph.node(parent_id).cloned()
            {
                let child_index = self
                    .graph
                    .edges()
                    .filter(|edge| edge.from == parent_id)
                    .count();
                let position = child_node_position(&parent, child_index);
                let sibling_id = self.add_node_at(position);

                if let Ok(edge_id) = self.graph.add_edge(parent_id, sibling_id, EdgeKind::Line)
                    && let Some(edge) = self.graph.edge(edge_id).cloned()
                {
                    self.history.push(GraphChange::AddEdge { edge });
                }

                sibling_id
            } else {
                let position = Point2D::new(
                    selected_node.position.x,
                    selected_node.position.y + selected_node.size.height + 24.0,
                );
                self.add_node_at(position)
            }
        } else {
            let viewport = self.camera.viewport_size();
            let center = self
                .camera
                .view_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
            self.add_node_at(center)
        };

        self.selected_node = Some(sibling_id);
        self.begin_text_edit(sibling_id, window, cx);
        cx.notify();
    }

    pub(crate) fn move_selected_node(&mut self, delta: Vector2D, cx: &mut Context<Self>) {
        if self.editing_node.is_some() || self.edge_draft.is_some() || self.eraser.pressed {
            return;
        }

        let Some(id) = self.selected_node else {
            return;
        };
        let Some(node) = self.graph.node(id) else {
            return;
        };

        let from = node.position;
        let to = from.translate(delta);
        let _ = self.graph.set_node_position(id, to);
        self.history.push(GraphChange::MoveNode { id, from, to });
        cx.notify();
    }

    pub(crate) fn move_node_up_action(
        &mut self,
        _: &MoveNodeUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(0.0, -ARROW_MOVE_STEP), cx);
    }

    pub(crate) fn move_node_down_action(
        &mut self,
        _: &MoveNodeDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(0.0, ARROW_MOVE_STEP), cx);
    }

    pub(crate) fn move_node_left_action(
        &mut self,
        _: &MoveNodeLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(-ARROW_MOVE_STEP, 0.0), cx);
    }

    pub(crate) fn move_node_right_action(
        &mut self,
        _: &MoveNodeRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(ARROW_MOVE_STEP, 0.0), cx);
    }

    pub(crate) fn edit_node_action(
        &mut self,
        _: &EditNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_node.is_some() {
            return;
        }

        let Some(id) = self.selected_node else {
            return;
        };

        self.begin_text_edit(id, window, cx);
    }

    fn camera_state(&self) -> CameraState {
        CameraState {
            location: self.camera.location(),
            scale: self.camera.scale(),
        }
    }

    fn save_to_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match save_project(path, &self.graph, self.camera_state()) {
            Ok(()) => {
                self.current_path = Some(path.to_path_buf());
            }
            Err(error) => eprintln!("failed to save project {}: {error}", path.display()),
        }
        cx.notify();
    }

    fn load_from_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match load_project(path) {
            Ok(project) => {
                self.graph = project.graph;
                self.camera
                    .restore_state(project.camera.location, project.camera.scale);
                self.current_path = Some(path.to_path_buf());
                self.history.clear();
                self.selected_node = None;
                self.editing_node = None;
                self.dragging_node = None;
                self.pending_move = None;
                self.edge_draft = None;
                self.reset_eraser();
            }
            Err(error) => eprintln!("failed to load project {}: {error}", path.display()),
        }
        cx.notify();
    }

    pub(crate) fn save_project_action(
        &mut self,
        _: &SaveProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.current_path.clone() {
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
            prompt: Some("Open ProGraph Project".into()),
        });

        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(path) = paths.drain(..).next()
                    && let Some(view) = this.upgrade()
                {
                    view.update(cx, |state, cx| state.load_from_path(&path, cx));
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => eprintln!("open dialog error: {error}"),
            Err(error) => eprintln!("open dialog channel error: {error}"),
        })
        .detach();
    }

    pub(crate) fn reset_camera_action(
        &mut self,
        _: &ResetCamera,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.camera.reset();
        cx.notify();
    }

    pub(crate) fn zoom_to_fit_action(
        &mut self,
        _: &ZoomToFit,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.graph.bounding_rect() {
            Some(bounds) => self.camera.zoom_to_fit(bounds),
            None => self.camera.reset(),
        }
        cx.notify();
    }

    pub(crate) fn toggle_theme_click(
        &mut self,
        _: &ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_theme(cx);
    }

    pub(crate) fn toggle_theme_action(
        &mut self,
        _: &ToggleTheme,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_theme(cx);
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.config.theme = match self.config.theme {
            Theme::Light => Theme::Dark,
            Theme::Dark => Theme::Light,
        };

        if let Some(path) = &self.config_path
            && let Err(error) = self.config.save(path)
        {
            eprintln!("failed to save config {}: {error}", path.display());
        }

        cx.notify();
    }

    pub(crate) fn undo_action(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_node.is_some() {
            return;
        }

        if let Some(changes) = self.history.undo() {
            for change in changes {
                change.revert(&mut self.graph);
            }
            self.sanitize_after_history();
        }
        cx.notify();
    }

    pub(crate) fn redo_action(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing_node.is_some() {
            return;
        }

        if let Some(changes) = self.history.redo() {
            for change in changes {
                change.apply(&mut self.graph);
            }
            self.sanitize_after_history();
        }
        cx.notify();
    }

    fn sanitize_after_history(&mut self) {
        if self
            .selected_node
            .is_some_and(|id| self.graph.node(id).is_none())
        {
            self.selected_node = None;
        }
        if self
            .editing_node
            .as_ref()
            .is_some_and(|edit| self.graph.node(edit.node_id).is_none())
        {
            self.editing_node = None;
        }
        if self
            .dragging_node
            .is_some_and(|(id, _)| self.graph.node(id).is_none())
        {
            self.dragging_node = None;
        }
        if self
            .pending_move
            .is_some_and(|(id, _)| self.graph.node(id).is_none())
        {
            self.pending_move = None;
        }
        if self
            .edge_draft
            .as_ref()
            .is_some_and(|draft| self.graph.node(draft.from).is_none())
        {
            self.edge_draft = None;
        }
    }

    pub(crate) fn begin_text_edit(
        &mut self,
        id: NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_node.is_some() {
            return;
        }

        let Some(node) = self.graph.node(id) else {
            return;
        };
        let value = node.text().to_string();
        let original_size = node.size;

        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(value)
                .submit_on_enter(true)
        });
        let events =
            cx.subscribe_in(
                &input,
                window,
                move |this, input, event, window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let value = input.read(cx).value().to_string();
                        this.commit_text_edit(id, value, window, cx);
                    }
                    InputEvent::Change => {
                        let value = input.read(cx).value().to_string();
                        let _ = this.graph.resize_node(id, text_node_size(&value));
                        cx.notify();
                    }
                    InputEvent::Focus => {}
                },
            );

        let focus_handle = input.read(cx).focus_handle(cx);
        window.focus(&focus_handle, cx);
        input.update(cx, |state, state_cx| state.select_all(window, state_cx));

        self.editing_node = Some(TextEdit {
            node_id: id,
            input,
            original_size,
            _events: events,
        });
        cx.notify();
    }

    pub(crate) fn commit_text_edit(
        &mut self,
        id: NodeId,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matches = self
            .editing_node
            .as_ref()
            .is_some_and(|edit| edit.node_id == id);
        if !matches {
            return;
        }

        let original_size = self
            .editing_node
            .as_ref()
            .map(|edit| edit.original_size)
            .unwrap_or(DEFAULT_NODE_SIZE);
        let from_text = self.graph.node(id).map(|node| node.text().to_string());
        let to_size = self
            .graph
            .node(id)
            .map(|node| node.size)
            .unwrap_or(original_size);

        let _ = self.graph.set_node_text(id, text.clone());
        if let Some(from_text) = from_text
            && (from_text != text || original_size != to_size)
        {
            self.history.push(GraphChange::EditText {
                id,
                from: from_text,
                to: text,
                from_size: original_size,
                to_size,
            });
        }

        self.editing_node = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn delete_node_at(&mut self, world_position: Point2D) -> bool {
        let Some(id) = self.graph.node_at(world_position) else {
            return false;
        };

        if let Some(change) = GraphChange::remove_node(&mut self.graph, id) {
            self.history.push(change);
        }

        if self.selected_node == Some(id) {
            self.selected_node = None;
        }
        if self.dragging_node.map(|(node_id, _)| node_id) == Some(id) {
            self.dragging_node = None;
        }
        if self.editing_node.as_ref().map(|edit| edit.node_id) == Some(id) {
            self.editing_node = None;
        }
        if self.edge_draft.as_ref().map(|draft| draft.from) == Some(id) {
            self.edge_draft = None;
        }

        true
    }

    pub(crate) fn start_edge_draft(&mut self, from: NodeId, end: Point2D) {
        self.selected_node = Some(from);
        self.dragging_node = None;
        self.edge_draft = Some(EdgeDraft { from, end });
    }

    pub(crate) fn update_edge_draft(&mut self, end: Point2D) {
        if let Some(draft) = &mut self.edge_draft {
            draft.end = end;
        }
    }

    pub(crate) fn finish_edge_draft(&mut self, end: Point2D) -> bool {
        let Some(draft) = self.edge_draft.take() else {
            return false;
        };

        let Some(target) = self.graph.node_at(end) else {
            return false;
        };
        if target == draft.from {
            return false;
        }

        if let Ok(edge_id) = self.graph.add_edge(draft.from, target, EdgeKind::Line)
            && let Some(edge) = self.graph.edge(edge_id).cloned()
        {
            self.history.push(GraphChange::AddEdge { edge });
        }
        self.selected_node = Some(target);
        true
    }

    pub(crate) fn begin_node_drag(&mut self, id: NodeId, world_position: Point2D) {
        self.selected_node = Some(id);
        let node_position = self.graph.node(id).unwrap().position;
        self.pending_move = Some((id, node_position));
        self.dragging_node = Some((id, node_position - world_position));
    }

    pub(crate) fn finish_node_drag(&mut self) {
        self.dragging_node = None;

        if let Some((id, from)) = self.pending_move.take()
            && let Some(node) = self.graph.node(id)
        {
            let to = node.position;
            if from != to {
                self.history.push(GraphChange::MoveNode { id, from, to });
            }
        }
    }

    pub(crate) fn begin_erase_gesture(&mut self, screen: Point2D, world: Point2D) {
        self.history.start_grouping();
        self.eraser.pressed = true;
        self.eraser.armed = true;
        self.eraser.last_screen = Some(screen);
        self.eraser.last_world = Some(world);
    }

    pub(crate) fn end_erase_gesture(&mut self) {
        self.history.end_grouping();
        self.reset_eraser();
    }

    pub(crate) fn reset_eraser(&mut self) {
        self.eraser.pressed = false;
        self.eraser.armed = false;
        self.eraser.last_screen = None;
        self.eraser.last_world = None;
    }

    pub(crate) fn cancel_interaction_action(
        &mut self,
        _: &CancelInteraction,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panning = false;
        self.last_pointer = None;
        self.movement_keys.clear();
        self.dragging_node = None;
        self.pending_move = None;
        self.selected_node = None;
        self.editing_node = None;
        self.edge_draft = None;
        self.history.end_grouping();
        self.reset_eraser();
        cx.notify();
    }

    pub(crate) fn world_position(&self, screen: Point<Pixels>) -> Point2D {
        self.camera.view_to_world(pointer_position(screen))
    }
}
