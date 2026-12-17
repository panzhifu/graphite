//! Shared application state owned by the UI layer.

use std::{path::PathBuf, sync::Arc};

use pg_history::DocumentHistory;
use pg_interaction::{Selection, ToolKind, ToolState, dispatch_action};
use pg_model::{
    ActorId, Camera, Command, Document, PluginRegistry, ProjectId, ProjectManifest,
    ResolvedCommand, Transaction,
};
use pg_plugin_host::{InstalledPlugin, PluginCatalog};
use pg_storage::{FileSystemStore, SqliteProjectStore};

use crate::canvas_tab::CanvasTabSnapshot;
use crate::pan_keys::PanKeys;
use crate::seed::seed_document;

const STORE_DIRECTORY: &str = "graphite-documents";

/// Short, readable document identity for the title bar.
pub(crate) fn short_document_id(id: &str) -> &str {
    id.rsplit('-').next().unwrap_or(id)
}

/// Creation tools owned by the UI layer (core crates stay GUI-free).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CreateKind {
    #[default]
    None,
    Rect,
    Ellipse,
    Video,
    Audio,
}

/// Footprint of a shape dropped with a double-click, in world units.
pub(crate) const DEFAULT_SHAPE_SIZE: (f64, f64) = (160.0, 100.0);

/// Screen-pixel travel below which a create press is a click, not a drag.
pub(crate) const MIN_CREATE_DRAG_PX: f64 = 4.0;

/// Mutable state shared by the canvas and every dock panel.
pub struct AppState {
    pub document: Document,
    pub history: DocumentHistory,
    pub store: FileSystemStore,
    pub plugins: Arc<PluginRegistry>,
    /// On-disk plugin catalog and display snapshot for the settings page.
    pub plugin_catalog: Arc<PluginCatalog>,
    pub installed_plugins: Vec<InstalledPlugin>,
    pub plugin_error: Option<String>,
    pub selection: Selection,
    pub tool: ToolState,
    pub(crate) resize: Option<pg_interaction::resize::ResizeDrag>,
    pub(crate) slider: Option<crate::node_ui::SliderDrag>,
    pub(crate) edit_error: Option<String>,
    pub wiring: pg_interaction::wires::Wiring,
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
    pub preferences: pg_config::model::WorkspacePreferences,
    pub autosave_seconds: u64,
    /// Base font size for canvas node text, from config.appearance.font_size.
    pub(crate) font: crate::seed::CanvasFont,
    pub panning: bool,
    pub last_screen: Option<(f32, f32)>,
    pub pan_keys: PanKeys,
    /// Screen-pixel distance, converted at the start of each gesture.
    snap_threshold_px: Option<u32>,
    /// Whether the canvas is running its frame-by-frame keyboard pan loop.
    pub pan_loop_active: bool,
    pub cursor_world: (f64, f64),
    pub document_title: String,
    pub dirty: bool,
    /// Collision strategy applied to move and resize gestures.
    pub collision_options: pg_model::collision::CollisionOptions,
    /// Snapshots of inactive canvas tabs; the active one lives in the fields above.
    pub(crate) tabs: Vec<CanvasTabSnapshot>,
    pub(crate) active_tab: usize,
    /// The currently open 剧目, if any.
    pub project: Option<ProjectManifest>,
    pub project_id: Option<ProjectId>,
    pub project_store: SqliteProjectStore,
    pub catalog: crate::project_tabs::Catalog,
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
        let home = pg_config::FileConfigStore::default_directory();
        let store = SqliteProjectStore::open(":memory:", home).unwrap_or_else(|error| {
            log::error!(target: "graphite", "failed to open SQLite store: {error}");
            panic!("failed to open SQLite store")
        });
        Self::new_with_store(store)
    }

    /// Fork this state for a second split pane. Durable state (project, tabs,
    /// preferences) is shared; transient gestures and view geometry are reset
    /// so the two panes can be edited independently. The copy gets a distinct
    /// actor id so edits from both panes can be attributed unambiguously.
    pub fn fork_for_pane(&self, actor: ActorId) -> Self {
        let mut forked = Self {
            document: self.document.clone(),
            history: self.history.clone(),
            store: self.store.clone(),
            plugins: self.plugins.clone(),
            plugin_catalog: self.plugin_catalog.clone(),
            installed_plugins: self.installed_plugins.clone(),
            plugin_error: self.plugin_error.clone(),
            selection: Selection::new(),
            tool: ToolState::with_collision_options(self.collision_options),
            resize: None,
            slider: None,
            edit_error: None,
            wiring: Default::default(),
            create_kind: CreateKind::None,
            create_start: None,
            camera: self.camera.clone(),
            actor,
            viewport: self.viewport,
            canvas_origin: self.canvas_origin,
            grid_visible: self.grid_visible,
            preferences: self.preferences.clone(),
            autosave_seconds: self.autosave_seconds,
            font: self.font.clone(),
            panning: false,
            last_screen: None,
            pan_keys: PanKeys::default(),
            snap_threshold_px: self.snap_threshold_px,
            pan_loop_active: false,
            cursor_world: self.cursor_world,
            document_title: self.document_title.clone(),
            dirty: self.dirty,
            collision_options: self.collision_options,
            tabs: self.tabs.clone(),
            active_tab: self.active_tab,
            project: self.project.clone(),
            project_id: self.project_id,
            project_store: self.project_store.clone(),
            catalog: crate::project_tabs::Catalog::default(),
            internal_clipboard: self.internal_clipboard.clone(),
            preview_transforms: Default::default(),
            show_welcome: self.show_welcome,
        };
        forked.document.set_local_actor(actor);
        forked
    }

    /// Construct state with an explicit project store (used by tests).
    pub fn new_with_store(project_store: SqliteProjectStore) -> Self {
        let font = crate::seed::CanvasFont::default();
        let (document, plugins) = crate::seed::seed_with_font(font.clone());
        let plugin_catalog = Arc::new(PluginCatalog::new(PluginCatalog::default_directory()));
        let actor = ActorId::from_u128(1);
        let document_title = format!("Untitled · {}", short_document_id(&document.id.to_string()));
        let mut state = Self {
            document,
            history: DocumentHistory::new(),
            store: FileSystemStore::new(PathBuf::from(STORE_DIRECTORY)),
            plugins: Arc::new(plugins),
            plugin_catalog,
            installed_plugins: Vec::new(),
            plugin_error: None,
            selection: Selection::new(),
            tool: ToolState::new(),
            resize: None,
            slider: None,
            edit_error: None,
            wiring: Default::default(),
            create_kind: CreateKind::None,
            create_start: None,
            camera: Camera::default(),
            actor,
            viewport: (800.0, 600.0),
            canvas_origin: (0.0, 0.0),
            grid_visible: true,
            preferences: Default::default(),
            autosave_seconds: 30,
            font,
            panning: false,
            last_screen: None,
            pan_keys: PanKeys::default(),
            snap_threshold_px: Some(pg_config::EditorConfig::default().snap_threshold_px),
            pan_loop_active: false,
            cursor_world: (0.0, 0.0),
            document_title,
            dirty: false,
            collision_options: pg_model::collision::CollisionOptions::default(),
            tabs: Vec::new(),
            active_tab: 0,
            project: None,
            project_id: None,
            project_store,
            catalog: Default::default(),
            internal_clipboard: None,
            preview_transforms: std::collections::BTreeMap::new(),
            show_welcome: true,
        };
        state.tabs = vec![CanvasTabSnapshot::from_state(&state)];
        state
    }

    pub(crate) fn configure_editor(&mut self, editor: &pg_config::EditorConfig) {
        use pg_model::collision::{CollisionOptions, CollisionStrategy};
        self.autosave_seconds = if editor.autosave_enabled {
            editor.autosave_interval_secs.max(1)
        } else {
            0
        };
        self.grid_visible = editor.grid_visible;
        self.snap_threshold_px = editor.smart_snap.then_some(editor.snap_threshold_px);
        self.collision_options = CollisionOptions::new(match editor.collision_strategy.as_str() {
            "block" => CollisionStrategy::Block,
            "none" => CollisionStrategy::None,
            _ => CollisionStrategy::Push,
        });
        self.tool = ToolState::with_collision_options(self.collision_options);
    }

    /// Apply appearance settings that affect canvas layout.
    pub(crate) fn configure_appearance(&mut self, font_size: u32) {
        self.font.set(font_size);
    }

    /// Rebuild the plugin registry from disk so enabled/disabled and installed
    /// plugins take effect immediately. The canvas observes `AppState` and
    /// redraws with the new registry on the next frame.
    pub(crate) fn reload_plugins(&mut self) {
        match self.plugin_catalog.list() {
            Ok(plugins) => self.installed_plugins = plugins,
            Err(error) => {
                self.plugin_error = Some(error.to_string());
                return;
            }
        }
        let base = crate::seed::seed_with_font(self.font.clone()).1;
        match self.plugin_catalog.build_registry(base) {
            Ok(registry) => {
                self.plugins = Arc::new(registry);
                self.plugin_error = None;
            }
            Err(error) => self.plugin_error = Some(error.to_string()),
        }
    }

    pub(crate) fn install_plugin(&mut self, path: &std::path::Path, name: &str) {
        let result = self.plugin_catalog.install(path, name);
        if let Err(error) = result {
            self.plugin_error = Some(error.to_string());
            return;
        }
        self.reload_plugins();
    }

    pub(crate) fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        if let Err(error) = self.plugin_catalog.set_enabled(id, enabled) {
            self.plugin_error = Some(error.to_string());
            return;
        }
        self.reload_plugins();
    }

    pub(crate) fn remove_plugin(&mut self, id: &str) {
        if let Err(error) = self.plugin_catalog.remove(id) {
            self.plugin_error = Some(error.to_string());
            return;
        }
        self.reload_plugins();
    }

    pub(crate) fn tool_pointer_down(
        &mut self,
        layout: &Document,
        world: pg_model::Point2D,
        shift: bool,
    ) -> pg_interaction::ToolOutcome {
        self.tool.set_snap_settings(pg_interaction::SnapSettings {
            enabled: self.snap_threshold_px.is_some(),
            threshold: pg_interaction::threshold_world(
                self.snap_threshold_px.unwrap_or_default() as f32,
                self.camera.scale.to_f32(),
            ),
            ..Default::default()
        });
        self.tool
            .pointer_down(layout, &mut self.selection, world, shift)
    }

    /// Number of open canvas tabs (including the active one).
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    #[cfg(test)]
    pub fn active_tab_index(&self) -> usize {
        self.active_tab
    }

    pub fn tab_titles(&self) -> Vec<String> {
        let mut titles: Vec<String> = self.tabs.iter().map(|tab| tab.title.clone()).collect();
        if let Some(title) = titles.get_mut(self.active_tab) {
            *title = self.document_title.clone();
        }
        titles
    }

    pub(crate) fn sync_active(&mut self) {
        let snapshot = CanvasTabSnapshot::from_state(self);
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab] = snapshot;
        }
    }

    /// Persist the active tab and restore `index` as the active one.
    pub fn switch_tab(&mut self, index: usize) {
        if index == self.active_tab {
            self.catalog.reveal(self.document.id);
            return;
        }
        if index >= self.tab_count() {
            return;
        }
        self.sync_active();
        let next = self.tabs[index].clone();
        next.restore_into(self);
        self.active_tab = index;
        self.catalog.reveal(self.document.id);
    }

    /// Test convenience for both the project and scratch states.
    #[cfg(test)]
    pub fn new_tab(&mut self) {
        if self.project_id.is_some() {
            let name = self.catalog.unique_name(std::path::Path::new(""), "Canvas");
            self.add_file(&PathBuf::from(format!("{name}.graphite")), None)
                .unwrap();
            return;
        }
        self.sync_active();
        let (mut document, _) = seed_document();
        document.set_local_actor(self.actor);
        let title = format!("Untitled · {}", short_document_id(&document.id.to_string()));
        let snapshot = CanvasTabSnapshot {
            document,
            history: DocumentHistory::new(),
            selection: Selection::new(),
            tool: ToolKind::Select,
            create_kind: CreateKind::None,
            camera: Camera::default(),
            title,
            dirty: false,
        };
        let new_index = self.active_tab + 1;
        self.tabs.insert(new_index, snapshot);
        self.active_tab = new_index;
        let next = self.tabs[new_index].clone();
        next.restore_into(self);
    }

    /// Close a clean view without deleting its canvas file.
    pub fn close_tab(&mut self, index: usize) {
        if self.tab_dirty(index) {
            return;
        }
        if index >= self.tab_count() {
            return;
        }
        if index == self.active_tab {
            self.catalog
                .cameras
                .insert(self.document.id, self.camera.clone());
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
        self.catalog.cameras.insert(
            self.tabs[index].document.id,
            self.tabs[index].camera.clone(),
        );
        self.tabs.remove(index);
        if index < self.active_tab {
            self.active_tab -= 1;
        }
    }

    fn reset_active_canvas(&mut self) {
        let (mut document, _) = seed_document();
        document.set_local_actor(self.actor);
        self.document = document;
        self.reset_canvas_state();
        self.document_title = format!(
            "Untitled · {}",
            short_document_id(&self.document.id.to_string())
        );
        self.active_tab = 0;
        if self.project_id.is_none() {
            self.tabs = vec![CanvasTabSnapshot::from_state(self)];
        }
    }

    /// Open a fresh untitled canvas in a new tab. Used when a split pane has
    /// no other tab to show, so two panes never edit the same document.
    #[cfg(test)]
    pub(crate) fn open_scratch_canvas(&mut self) {
        self.sync_active();
        let (mut document, _) = seed_document();
        document.set_local_actor(self.actor);
        let title = format!("Untitled · {}", short_document_id(&document.id.to_string()));
        let snapshot = CanvasTabSnapshot {
            document,
            history: DocumentHistory::new(),
            selection: Selection::new(),
            tool: ToolKind::Select,
            create_kind: CreateKind::None,
            camera: Camera::default(),
            title,
            dirty: false,
        };
        self.active_tab = self.tabs.len();
        self.tabs.push(snapshot.clone());
        snapshot.restore_into(self);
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

    pub(crate) fn canvas_point(&self, x: f32, y: f32) -> pg_model::Point2D {
        pg_model::Point2D::from_f64(
            (x - self.canvas_origin.0) as f64,
            (y - self.canvas_origin.1) as f64,
        )
    }

    /// Convert a window-space mouse position to world coordinates.
    pub fn screen_to_world(&self, x: f32, y: f32) -> pg_model::Point2D {
        self.camera.screen_to_world(
            self.canvas_point(x, y),
            pg_model::Size2D::from_f64(self.viewport.0 as f64, self.viewport.1 as f64),
        )
    }

    /// Fit all nodes into the viewport: centre the camera on the content
    /// bounding box and choose a scale that shows everything with a margin.
    /// This is the recovery path for nodes panned out of view; it works for
    /// any number of nodes, unlike hard clamping the camera or each node.
    pub fn fit_to_content(&mut self) {
        if self.document.nodes().is_empty() {
            self.camera.center = pg_model::Point2D::from_f64(0.0, 0.0);
            self.camera.set_scale(pg_model::Fixed::ONE);
            return;
        }
        let margin = 40.0_f64;
        let mut min_x = f64::MAX;
        let mut min_y = f64::MAX;
        let mut max_x = f64::MIN;
        let mut max_y = f64::MIN;
        for (_, node) in self.document.nodes().iter() {
            let x = node.transform.position.x.to_f64();
            let y = node.transform.position.y.to_f64();
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x + node.transform.size.width.to_f64());
            max_y = max_y.max(y + node.transform.size.height.to_f64());
        }
        let content_w = (max_x - min_x + margin * 2.0).max(1.0);
        let content_h = (max_y - min_y + margin * 2.0).max(1.0);
        let scale_x = self.viewport.0 as f64 / content_w;
        let scale_y = self.viewport.1 as f64 / content_h;
        let scale = scale_x.min(scale_y).min(1.0); // never zoom past 100%
        self.camera.set_scale(pg_model::Fixed::from_f64(scale));
        self.camera.center =
            pg_model::Point2D::from_f64((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
    }

    /// The single write path for canvas commands.
    pub fn commit_commands(&mut self, mut commands: Vec<Command>) {
        pg_model::group::append_fit_commands(&self.document, &mut commands);
        self.commit_exact_commands(commands);
    }

    /// Record one undo unit without changing the set of affected nodes.
    pub(crate) fn commit_exact_commands(&mut self, commands: Vec<Command>) {
        let Some(first) = commands.first() else {
            return;
        };
        self.cancel_drag();
        let tx = Transaction::new(first.transaction, self.actor, commands);
        match self.history.record(&mut self.document, tx) {
            Ok(()) => self.transaction_recorded(),
            Err(error) => {
                self.edit_error = Some(format!("{error:?}"));
                log::warn!(target: "graphite", "commit rejected: {error:?}");
            }
        }
    }

    pub(crate) fn transaction_recorded(&mut self) {
        self.dirty = true;
        self.clear_folded_selection();
        self.wiring.selected = self
            .wiring
            .selected
            .filter(|id| self.document.is_edge_visible(*id));
    }

    fn clear_folded_selection(&mut self) {
        for id in self.selection.to_vec() {
            if self.document.is_branch_hidden(id) {
                self.selection.remove(id);
            }
        }
    }

    /// Replace a node's text via the CRDT path (single undo unit). This is the
    /// canonical text store; rendering projects it into the node view.
    pub fn set_node_text(&mut self, node: pg_model::NodeId, text: &str) {
        use pg_model::{CharId, EventId, TextBuffer, TextOp};
        let (live, existing) = {
            let doc = &self.document;
            (
                doc.text_buffer(node)
                    .map(TextBuffer::live_chars)
                    .unwrap_or_default(),
                doc.text_buffer(node).cloned().unwrap_or_default(),
            )
        };
        // Advance the document lamport via the command's revision so the next
        // replacement gets fresh CharIds. Previously this revision was hardcoded
        // to 1, so successive edits generated identical ids and inserts were
        // silently dropped by the CRDT (leaving only deletes = empty text).
        let base = self.document.revision_for(self.actor);
        let anchor: Option<CharId> = live.last().map(|(id, _)| *id);
        let mut ops: Vec<TextOp> = live
            .iter()
            .map(|(target, _)| TextOp::Delete { target: *target })
            .collect();
        if !text.is_empty() {
            let mut scratch = existing;
            ops.extend(scratch.insert_ops(text, anchor, base));
        }
        if ops.is_empty() {
            return;
        }
        // insert_ops assigns CharIds base.lamport..base.lamport+len-1. The
        // command revision must cover the highest id so Document::lamport
        // advances past all of them; otherwise the next edit reuses ids and
        // the CRDT silently drops the new inserts.
        let revision = if text.is_empty() {
            base
        } else {
            pg_model::Revision::new(base.lamport() + text.chars().count() as u64, self.actor)
        };
        let command = Command::new(
            EventId::new(),
            pg_model::TransactionId::new(),
            self.actor,
            revision,
            vec![],
            ResolvedCommand::EditText { node, ops },
        );
        self.commit_commands(vec![command]);
    }

    /// Submit one resolved command as its own undo unit.
    pub fn submit_payload(&mut self, payload: ResolvedCommand) {
        self.submit_payloads(vec![payload]);
    }

    pub fn submit_payloads(&mut self, payloads: Vec<ResolvedCommand>) {
        self.commit_commands(self.commands_for(payloads));
    }

    pub(crate) fn commands_for(&self, payloads: Vec<ResolvedCommand>) -> Vec<Command> {
        use pg_model::{EventId, Revision, TransactionId};
        let tx = TransactionId::new();
        payloads
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                Command::new(
                    EventId::new(),
                    tx,
                    self.actor,
                    Revision::new(self.document.lamport() + i as u64 + 1, self.actor),
                    vec![],
                    p,
                )
            })
            .collect()
    }

    /// Invoke a plugin-declared operation on a node through the command path.
    pub fn invoke_node_operation(
        &mut self,
        node: pg_model::NodeId,
        operation: &str,
        payload: serde_json::Value,
    ) {
        match operation {
            "shape.set_label" => {
                let label = payload
                    .get("label")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string();
                self.set_node_text(node, &label);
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
            self.transaction_recorded();
        }
    }

    pub fn undo(&mut self) -> bool {
        self.cancel_drag();
        self.wiring.selected = None;
        let changed = self.history.undo(&mut self.document);
        self.clear_folded_selection();
        self.dirty |= changed;
        changed
    }

    pub fn redo(&mut self) -> bool {
        self.cancel_drag();
        self.wiring.selected = None;
        let changed = self.history.redo(&mut self.document);
        self.clear_folded_selection();
        self.dirty |= changed;
        changed
    }

    pub fn save(&mut self) {
        if let Err(error) = self.try_save_tab(self.active_tab) {
            self.edit_error = Some(error);
        }
    }

    #[cfg(test)]
    pub fn create_project(&mut self, name: &str) -> Result<(), String> {
        let doc = seed_document().0;
        let (store, manifest) = SqliteProjectStore::create_folder_with_canvas(
            self.project_store.projects_root(),
            name,
            &doc,
            std::path::Path::new("主画布.graphite"),
        )?;
        self.attach_folder(store, manifest, true)
    }

    #[cfg(test)]
    pub fn open_project(&mut self, id: ProjectId) -> Result<(), String> {
        let (store, manifest) = SqliteProjectStore::open_folder(
            self.project_store.folder_root().ok_or("Missing project")?,
        )?;
        assert_eq!(manifest.id, id);
        self.attach_folder(store, manifest, true)
    }

    pub(crate) fn reset_canvas_state(&mut self) {
        self.history = DocumentHistory::new();
        self.selection = Selection::new();
        self.tool = ToolState::with_collision_options(self.collision_options);
        self.resize = None;
        self.slider = None;
        self.edit_error = None;
        self.wiring = Default::default();
        self.preview_transforms.clear();
        self.create_kind = CreateKind::None;
        self.create_start = None;
        self.camera = Camera::default();
        self.dirty = false;
    }

    pub fn cancel_drag(&mut self) {
        self.resize = None;
        self.slider = None;
        self.edit_error = None;
        self.wiring.cancel();
        self.tool.cancel();
        self.preview_transforms.clear();
        self.create_start = None;
    }

    pub fn set_tool(&mut self, tool: ToolKind) {
        self.cancel_drag();
        self.wiring.selected = None;
        self.panning = false;
        self.last_screen = None;
        self.create_kind = CreateKind::None;
        self.tool.set_tool(tool);
    }

    pub fn set_create_kind(&mut self, kind: CreateKind) {
        self.cancel_drag();
        self.wiring.selected = None;
        self.create_kind = kind;
    }

    pub fn zoom(&mut self, factor: f64) {
        let center = (self.viewport.0 as f64 / 2.0, self.viewport.1 as f64 / 2.0);
        self.camera.zoom_at_screen(
            pg_model::Point2D::from_f64(center.0, center.1),
            pg_model::Fixed::from_f64(factor),
            pg_model::Size2D::from_f64(self.viewport.0 as f64, self.viewport.1 as f64),
        );
    }

    pub fn run_action(&mut self, action: &str) {
        use pg_interaction::ActionOutcome as O;
        if action == pg_interaction::action_names::DELETE
            && self.selection.is_empty()
            && let Some(id) = self.wiring.selected
        {
            self.submit_wires(vec![ResolvedCommand::RemoveEdge { id }]);
            return;
        }
        if action == pg_interaction::action_names::SELECT_ALL {
            self.wiring.selected = None;
        }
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
            Ok(O::CommandsAndSelection {
                commands,
                selection,
            }) => {
                self.commit_commands(commands);
                self.selection.set(selection);
                self.wiring.selected = None;
            }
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
                "save-as requires a workspace destination"
            ),
            Ok(O::None) => {}
            Err(error) => log::warn!(target: "graphite", "action {action} failed: {error}"),
        }
        self.drain_external_edits();
    }
}

#[cfg(test)]
#[path = "app_state_tests.rs"]
pub(crate) mod tests;
