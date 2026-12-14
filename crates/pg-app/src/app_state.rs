//! Shared application state owned by the UI layer.

use std::{path::PathBuf, sync::Arc};

use pg_history::DocumentHistory;
use pg_interaction::{Selection, ToolKind, ToolState, dispatch_action};
use pg_model::{
    ActorId, Camera, Command, Document, PluginRegistry, ProjectId, ProjectManifest, Transaction,
};
use pg_storage::{DocumentStore, FileSystemStore, SqliteProjectStore};

use crate::canvas_tab::CanvasTabSnapshot;
use crate::pan_keys::PanKeys;
use crate::seed::seed_document;

const STORE_DIRECTORY: &str = "graphite-documents";

/// Short, readable document identity for the title bar.
fn short_document_id(id: &str) -> &str {
    id.rsplit('-').next().unwrap_or(id)
}

/// Creation tools owned by the UI layer (core crates stay GUI-free).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CreateKind {
    #[default]
    None,
    Rect,
    Ellipse,
}

/// Footprint of a shape dropped with a double-click, in world units.
const DEFAULT_SHAPE_SIZE: (f64, f64) = (160.0, 100.0);

/// Screen-pixel travel below which a create press is a click, not a drag.
const MIN_CREATE_DRAG_PX: f64 = 4.0;

/// Mutable state shared by the canvas and every dock panel.
pub struct AppState {
    pub document: Document,
    pub history: DocumentHistory,
    pub store: FileSystemStore,
    pub plugins: Arc<PluginRegistry>,
    pub selection: Selection,
    pub tool: ToolState,
    pub create_kind: CreateKind,
    pub create_start: Option<pg_model::Point2D>,
    pub camera: Camera,
    pub actor: ActorId,
    pub viewport: (f32, f32),
    /// Origin of the canvas element within the window, in pixels. Mouse event
    /// positions are window-relative, so they must be offset by this before
    /// converting to world space.
    pub canvas_origin: (f32, f32),
    pub grid_visible: bool,
    pub panning: bool,
    pub last_screen: Option<(f32, f32)>,
    pub pan_keys: PanKeys,
    /// Whether the canvas is running its frame-by-frame keyboard pan loop.
    pub pan_loop_active: bool,
    pub cursor_world: (f64, f64),
    pub document_title: String,
    pub dirty: bool,
    /// Snapshots of inactive canvas tabs; the active one lives in the fields above.
    tabs: Vec<CanvasTabSnapshot>,
    active_tab: usize,
    /// The currently open 剧目, if any.
    pub project: Option<ProjectManifest>,
    pub project_id: Option<ProjectId>,
    pub project_store: SqliteProjectStore,
    /// Typed in-memory clipboard for graph copy/paste.
    pub internal_clipboard: Option<pg_model::ClipboardPayload>,
    /// Live drag preview transforms (not committed to history). Applied to the
    /// render snapshot only so nodes follow the cursor during a drag.
    pub preview_transforms: std::collections::BTreeMap<pg_model::NodeId, pg_model::Transform2D>,
    /// Whether the start-up navigation overlay is visible.
    pub show_welcome: bool,
}

impl AppState {
    pub fn new() -> Self {
        let store = SqliteProjectStore::open(
            PathBuf::from(STORE_DIRECTORY).join("graphite.db"),
            PathBuf::from(STORE_DIRECTORY).join("projects"),
        )
        .unwrap_or_else(|error| {
            log::error!(target: "graphite", "failed to open SQLite store: {error}");
            panic!("failed to open SQLite store")
        });
        Self::new_with_store(store)
    }

    /// Construct state with an explicit project store (used by tests).
    pub fn new_with_store(project_store: SqliteProjectStore) -> Self {
        let (document, plugins) = seed_document();
        let actor = ActorId::from_u128(1);
        let document_title = format!("Untitled · {}", short_document_id(&document.id.to_string()));
        let mut state = Self {
            document,
            history: DocumentHistory::new(),
            store: FileSystemStore::new(PathBuf::from(STORE_DIRECTORY)),
            plugins: Arc::new(plugins),
            selection: Selection::new(),
            tool: ToolState::new(),
            create_kind: CreateKind::None,
            create_start: None,
            camera: Camera::default(),
            actor,
            viewport: (800.0, 600.0),
            canvas_origin: (0.0, 0.0),
            grid_visible: true,
            panning: false,
            last_screen: None,
            pan_keys: PanKeys::default(),
            pan_loop_active: false,
            cursor_world: (0.0, 0.0),
            document_title,
            dirty: false,
            tabs: Vec::new(),
            active_tab: 0,
            project: None,
            project_id: None,
            project_store,
            internal_clipboard: None,
            preview_transforms: std::collections::BTreeMap::new(),
            show_welcome: true,
        };
        state.tabs = vec![CanvasTabSnapshot::from_state(&state)];
        state
    }

    /// Number of open canvas tabs (including the active one).
    pub fn tab_count(&self) -> usize {
        self.tabs.len().max(1)
    }

    pub fn active_tab_index(&self) -> usize {
        self.active_tab
    }

    pub fn tab_titles(&self) -> Vec<String> {
        let mut titles: Vec<String> = self.tabs.iter().map(|tab| tab.title.clone()).collect();
        if titles.is_empty() {
            titles.push(self.document_title.clone());
        } else if let Some(title) = titles.get_mut(self.active_tab) {
            *title = self.document_title.clone();
        }
        titles
    }

    fn sync_active(&mut self) {
        let snapshot = CanvasTabSnapshot::from_state(self);
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab] = snapshot;
        }
    }

    /// Persist the active tab and restore `index` as the active one.
    pub fn switch_tab(&mut self, index: usize) {
        if index >= self.tab_count() || index == self.active_tab {
            return;
        }
        self.sync_active();
        let next = self.tabs[index].clone();
        next.restore_into(self);
        self.active_tab = index;
    }

    /// Open a new blank canvas tab and make it active.
    pub fn new_tab(&mut self) {
        self.sync_active();
        let (mut document, _) = seed_document();
        document.set_local_actor(self.actor);
        let title = format!("Untitled · {}", short_document_id(&document.id.to_string()));
        let snapshot = CanvasTabSnapshot {
            document,
            history: DocumentHistory::new(),
            selection: Selection::new(),
            tool: ToolState::new(),
            create_kind: CreateKind::None,
            create_start: None,
            camera: Camera::default(),
            viewport: self.viewport,
            title,
            dirty: false,
        };
        let new_index = self.active_tab + 1;
        self.tabs.insert(new_index, snapshot);
        self.active_tab = new_index;
        let next = self.tabs[new_index].clone();
        next.restore_into(self);
    }

    /// Close a tab. The last remaining tab is reset to a blank canvas.
    pub fn close_tab(&mut self, index: usize) {
        if index >= self.tab_count() {
            return;
        }
        if self.tabs.is_empty() {
            self.reset_active_canvas();
            return;
        }
        if index == self.active_tab {
            self.tabs.remove(index);
            if self.tabs.is_empty() {
                self.reset_active_canvas();
            } else {
                let next_index = index.min(self.tabs.len() - 1);
                let next = self.tabs[next_index].clone();
                next.restore_into(self);
                self.active_tab = next_index;
            }
            return;
        }
        self.tabs.remove(index);
        if index < self.active_tab {
            self.active_tab -= 1;
        }
    }

    fn reset_active_canvas(&mut self) {
        let (mut document, _) = seed_document();
        document.set_local_actor(self.actor);
        self.document = document;
        self.history = DocumentHistory::new();
        self.selection = Selection::new();
        self.tool = ToolState::new();
        self.create_kind = CreateKind::None;
        self.create_start = None;
        self.camera = Camera::default();
        self.document_title = format!(
            "Untitled · {}",
            short_document_id(&self.document.id.to_string())
        );
        self.dirty = false;
        self.active_tab = 0;
        self.tabs = vec![CanvasTabSnapshot::from_state(self)];
    }

    pub fn set_viewport(&mut self, width: f32, height: f32) {
        if width > 0.0 && height > 0.0 {
            self.viewport = (width, height);
        }
    }

    /// Record where the canvas element sits inside the window so window-space
    /// mouse coordinates can be converted to canvas-local coordinates.
    pub fn set_canvas_origin(&mut self, x: f32, y: f32) {
        self.canvas_origin = (x, y);
    }

    /// Convert a window-space mouse position to world coordinates.
    pub fn screen_to_world(&self, x: f32, y: f32) -> pg_model::Point2D {
        let local_x = x - self.canvas_origin.0;
        let local_y = y - self.canvas_origin.1;
        self.camera.screen_to_world(
            pg_model::Point2D::from_f64(local_x as f64, local_y as f64),
            pg_model::Size2D::from_f64(self.viewport.0 as f64, self.viewport.1 as f64),
        )
    }

    /// Clamp a node transform so the whole node stays inside the currently
    /// visible world rect. Used during drags so a node can never be pushed
    /// out of the viewport and become impossible to grab again.
    pub fn clamp_transform_to_view(
        &self,
        transform: pg_model::Transform2D,
    ) -> pg_model::Transform2D {
        let view = self.camera.visible_world_rect(pg_model::Size2D::from_f64(
            self.viewport.0 as f64,
            self.viewport.1 as f64,
        ));
        let margin = pg_model::Fixed::from_f64(8.0);
        let min = pg_model::Point2D::new(view.min().x + margin, view.min().y + margin);
        let max = pg_model::Point2D::new(
            view.max().x - transform.size.width - margin,
            view.max().y - transform.size.height - margin,
        );
        // If the node is larger than the view, keep it at the top-left edge.
        let clamped_x = if min.x > max.x {
            view.min().x
        } else {
            transform.position.x.clamp(min.x, max.x)
        };
        let clamped_y = if min.y > max.y {
            view.min().y
        } else {
            transform.position.y.clamp(min.y, max.y)
        };
        pg_model::Transform2D {
            position: pg_model::Point2D::new(clamped_x, clamped_y),
            ..transform
        }
    }

    /// Clamp the camera center so the visible viewport always overlaps the
    /// node content. Panning the canvas can then never push every node out of
    /// view and make them impossible to recover.
    pub fn clamp_camera_to_content(&mut self) {
        if self.document.nodes().is_empty() {
            return;
        }
        let margin = 60.0_f64;
        let mut min_x = f64::MAX;
        let mut min_y = f64::MAX;
        let mut max_x = f64::MIN;
        let mut max_y = f64::MIN;
        for (_, node) in self.document.nodes().iter() {
            let x = node.transform.position.x.to_f64();
            let y = node.transform.position.y.to_f64();
            let w = node.transform.size.width.to_f64();
            let h = node.transform.size.height.to_f64();
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x + w);
            max_y = max_y.max(y + h);
        }

        let scale = self.camera.scale.to_f64();
        // Viewport is in screen pixels; convert its half-extent to world units.
        let half_w = self.viewport.0 as f64 / 2.0 / scale;
        let half_h = self.viewport.1 as f64 / 2.0 / scale;
        // Allow the viewport edge to go `margin` (world units) past the
        // content on each side, but no further, so content stays recoverable.
        let min_center_x = min_x - half_w + margin;
        let max_center_x = max_x + half_w - margin;
        let min_center_y = min_y - half_h + margin;
        let max_center_y = max_y + half_h - margin;
        let cx = self.camera.center.x.to_f64();
        let cy = self.camera.center.y.to_f64();
        let clamped_cx = if min_center_x > max_center_x {
            (min_x + max_x) / 2.0
        } else {
            cx.clamp(min_center_x, max_center_x)
        };
        let clamped_cy = if min_center_y > max_center_y {
            (min_y + max_y) / 2.0
        } else {
            cy.clamp(min_center_y, max_center_y)
        };
        if clamped_cx != cx || clamped_cy != cy {
            self.camera.center = pg_model::Point2D::from_f64(clamped_cx, clamped_cy);
        }
    }

    /// The single write path for canvas commands.
    pub fn commit_commands(&mut self, commands: Vec<Command>) {
        let Some(first) = commands.first() else {
            return;
        };
        let tx = first.transaction;
        match self.history.record(
            &mut self.document,
            Transaction::new(tx, self.actor, commands),
        ) {
            Ok(()) => self.dirty = true,
            Err(error) => log::warn!(target: "graphite", "commit rejected: {error:?}"),
        }
    }

    /// Submit one resolved command as its own undo unit.
    pub fn submit_payload(&mut self, payload: pg_model::ResolvedCommand) {
        use pg_model::{Command, EventId, Revision};
        let actor = self.actor;
        let command = Command::new(
            EventId::new(),
            pg_model::TransactionId::new(),
            actor,
            Revision::new(1, actor),
            vec![],
            payload,
        );
        self.commit_commands(vec![command]);
    }

    /// Invoke a plugin-declared operation on a node through the command path.
    pub fn invoke_node_operation(
        &mut self,
        node: pg_model::NodeId,
        operation: &str,
        payload: serde_json::Value,
    ) {
        use pg_model::ResolvedCommand;
        match operation {
            "shape.set_label" => {
                let label = payload
                    .get("label")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string();
                self.submit_payload(ResolvedCommand::SetAttribute {
                    target: pg_model::AttributeTarget::Node(node),
                    key: "label".into(),
                    value: pg_model::AttrValue::Str(label),
                });
            }
            other => {
                let kind = self
                    .document
                    .nodes()
                    .get(node)
                    .map(|node| node.kind)
                    .unwrap_or_else(|| pg_model::KindId::from_u128(0));
                self.submit_payload(ResolvedCommand::Custom {
                    target: Some(node),
                    kind,
                    operation: other.into(),
                    payload,
                });
            }
        }
    }

    pub fn drain_external_edits(&mut self) {
        for edit in self.document.drain_pending_edits() {
            self.history.record_committed(&mut self.document, edit);
            self.dirty = true;
        }
    }

    pub fn undo(&mut self) -> bool {
        let changed = self.history.undo(&mut self.document);
        self.dirty |= changed;
        changed
    }

    pub fn redo(&mut self) -> bool {
        let changed = self.history.redo(&mut self.document);
        self.dirty |= changed;
        changed
    }

    pub fn save(&mut self) {
        let result = if let Some(project_id) = self.project_id {
            self.project_store.save_canvas(project_id, &self.document)
        } else {
            self.store.save(&self.document)
        };
        match result {
            Ok(()) => {
                self.dirty = false;
                // Refresh the cached manifest after a successful project save.
                if let Some(project_id) = self.project_id
                    && let Ok(manifest) = self.project_store.open_project(project_id)
                {
                    self.project = Some(manifest);
                }
                log::info!(target: "graphite", "saved {}", self.document_title);
            }
            Err(error) => log::error!(target: "graphite", "save failed: {error}"),
        }
    }

    /// Projects known to SQLite, most recently updated first.
    pub fn recent_projects(&self) -> Vec<pg_model::ProjectManifest> {
        self.project_store.list().unwrap_or_default()
    }

    /// Create a new 剧目 and open its first blank canvas.
    pub fn create_project(&mut self, name: impl Into<String>) -> Result<(), String> {
        let manifest = self.project_store.create(name)?;
        let (mut document, _) = seed_document();
        document.set_local_actor(self.actor);
        let id = document.id;
        let manifest = self.project_store.add_canvas(manifest.id, &document)?;
        self.project_id = Some(manifest.id);
        self.project = Some(manifest);
        self.document = document;
        self.reset_canvas_state();
        self.document_title = format!("Untitled · {}", short_document_id(&id.to_string()));
        self.tabs = vec![CanvasTabSnapshot::from_state(self)];
        self.active_tab = 0;
        Ok(())
    }

    /// Open a 剧目, replacing all tabs with its canvases. Wired to the project
    /// switcher in the next batch; kept public as the project entry point.
    #[allow(dead_code)]
    pub fn open_project(&mut self, id: ProjectId) -> Result<(), String> {
        let manifest = self.project_store.open_project(id)?;
        let mut snapshots = Vec::new();
        for canvas_id in &manifest.canvas_ids {
            let mut document = self.project_store.load_canvas(id, *canvas_id)?;
            document.set_local_actor(self.actor);
            snapshots.push(CanvasTabSnapshot {
                document,
                history: DocumentHistory::new(),
                selection: Selection::new(),
                tool: ToolState::new(),
                create_kind: CreateKind::None,
                create_start: None,
                camera: Camera::default(),
                viewport: (800.0, 600.0),
                title: format!("Untitled · {}", short_document_id(&canvas_id.to_string())),
                dirty: false,
            });
        }
        self.project_id = Some(id);
        self.project = Some(manifest.clone());
        if let Some(first) = snapshots.first().cloned() {
            first.restore_into(self);
        }
        self.tabs = snapshots;
        self.active_tab = 0;
        // Keep the active tab mirrored in the snapshot list.
        if !self.tabs.is_empty() {
            self.tabs[0] = CanvasTabSnapshot::from_state(self);
        }
        Ok(())
    }

    /// Add a new blank canvas to the current project. Wired to the project
    /// panel in the next batch.
    #[allow(dead_code)]
    pub fn add_canvas_to_project(&mut self) -> Result<(), String> {
        let project_id = self
            .project_id
            .ok_or_else(|| "no project open".to_string())?;
        let (mut document, _) = seed_document();
        document.set_local_actor(self.actor);
        let manifest = self.project_store.add_canvas(project_id, &document)?;
        self.project = Some(manifest);
        self.sync_active();
        let new_index = self.tabs.len();
        let title = format!("Untitled · {}", short_document_id(&document.id.to_string()));
        self.tabs.push(CanvasTabSnapshot {
            document,
            history: DocumentHistory::new(),
            selection: Selection::new(),
            tool: ToolState::new(),
            create_kind: CreateKind::None,
            create_start: None,
            camera: Camera::default(),
            viewport: self.viewport,
            title: title.clone(),
            dirty: false,
        });
        self.active_tab = new_index;
        let next = self.tabs[new_index].clone();
        next.restore_into(self);
        Ok(())
    }

    fn reset_canvas_state(&mut self) {
        self.history = DocumentHistory::new();
        self.selection = Selection::new();
        self.tool = ToolState::new();
        self.create_kind = CreateKind::None;
        self.create_start = None;
        self.camera = Camera::default();
        self.dirty = false;
    }

    pub fn set_tool(&mut self, tool: ToolKind) {
        self.panning = false;
        self.last_screen = None;
        self.create_kind = CreateKind::None;
        self.create_start = None;
        self.tool.set_tool(tool);
    }

    pub fn set_create_kind(&mut self, kind: CreateKind) {
        self.create_kind = kind;
        self.create_start = None;
    }

    /// Dismiss the start-up navigation overlay.
    pub fn close_welcome(&mut self) {
        self.show_welcome = false;
    }

    pub fn zoom(&mut self, factor: f64) {
        let center = (self.viewport.0 as f64 / 2.0, self.viewport.1 as f64 / 2.0);
        self.camera.zoom_at_screen(
            pg_model::Point2D::from_f64(center.0, center.1),
            pg_model::Fixed::from_f64(factor),
            pg_model::Size2D::from_f64(self.viewport.0 as f64, self.viewport.1 as f64),
        );
        self.clamp_camera_to_content();
    }

    pub fn run_action(&mut self, action: &str) {
        use pg_interaction::ActionOutcome as O;
        let mut sequence = 0u64;
        let outcome = dispatch_action(
            action,
            &self.document,
            &self.selection,
            self.actor,
            pg_model::TransactionId::new(),
            &mut sequence,
        );
        match outcome {
            Ok(O::Commands(commands)) => self.commit_commands(commands),
            Ok(O::SetSelection(ids)) => self.selection.set(ids),
            Ok(O::Zoom(factor)) => self.zoom(factor.to_f64()),
            Ok(O::Undo) => {
                self.undo();
            }
            Ok(O::Redo) => {
                self.redo();
            }
            Ok(O::Save) => self.save(),
            Ok(O::SaveAs) => log::warn!(
                target: "graphite",
                "save-as is not implemented yet; the document was not saved"
            ),
            Ok(O::None) => {}
            Err(error) => log::warn!(target: "graphite", "action {action} failed: {error}"),
        }
        self.drain_external_edits();
    }

    /// Create a shape from a drag rectangle in world space.
    pub fn create_shape(
        &mut self,
        kind: CreateKind,
        start: pg_model::Point2D,
        end: pg_model::Point2D,
    ) {
        use pg_model::{Command, EventId, KindId, ResolvedCommand, Revision, Transform2D};
        let (CreateKind::Rect | CreateKind::Ellipse) = kind else {
            return;
        };
        let min_x = start.x.to_f64().min(end.x.to_f64());
        let min_y = start.y.to_f64().min(end.y.to_f64());
        let width = (start.x.to_f64() - end.x.to_f64()).abs().max(20.0);
        let height = (start.y.to_f64() - end.y.to_f64()).abs().max(20.0);
        let kind_id = match kind {
            CreateKind::Rect => KindId::from_u128(1),
            CreateKind::Ellipse => KindId::from_u128(2),
            CreateKind::None => return,
        };
        let command = Command::new(
            EventId::new(),
            pg_model::TransactionId::new(),
            self.actor,
            Revision::new(1, self.actor),
            vec![],
            ResolvedCommand::AddNode {
                id: pg_model::NodeId::new(),
                kind: kind_id,
                parent: None,
                position: self.document.roots().len() as u8,
                transform: Transform2D::at(min_x, min_y, width, height),
            },
        );
        self.commit_commands(vec![command]);
    }

    /// Create a shape spanning the drag started by a press. A press that
    /// barely moved is a click rather than a drag, so it creates nothing.
    pub fn finish_create_drag(&mut self, end: pg_model::Point2D) {
        let Some(start) = self.create_start.take() else {
            return;
        };
        let min_drag = pg_model::Fixed::from_f64(MIN_CREATE_DRAG_PX) / self.camera.scale;
        if start.distance_squared_to(end) >= min_drag * min_drag {
            self.create_shape(self.create_kind, start, end);
        }
    }

    /// Create a default-sized rect centred on a point. Used for the
    /// double-click-on-empty-canvas gesture, which works without first
    /// activating a creation tool.
    pub fn create_default_shape_at(&mut self, center: pg_model::Point2D) {
        let (half_width, half_height) = (DEFAULT_SHAPE_SIZE.0 / 2.0, DEFAULT_SHAPE_SIZE.1 / 2.0);
        let (x, y) = (center.x.to_f64(), center.y.to_f64());
        self.create_shape(
            CreateKind::Rect,
            pg_model::Point2D::from_f64(x - half_width, y - half_height),
            pg_model::Point2D::from_f64(x + half_width, y + half_height),
        );
    }

    /// Create a default-sized shape centred on a point in world space.
    pub fn create_shape_at(&mut self, center: pg_model::Point2D) {
        let (half_width, half_height) = (DEFAULT_SHAPE_SIZE.0 / 2.0, DEFAULT_SHAPE_SIZE.1 / 2.0);
        let (x, y) = (center.x.to_f64(), center.y.to_f64());
        self.create_shape(
            self.create_kind,
            pg_model::Point2D::from_f64(x - half_width, y - half_height),
            pg_model::Point2D::from_f64(x + half_width, y + half_height),
        );
    }
}

#[cfg(test)]
#[path = "app_state_tests.rs"]
mod tests;
