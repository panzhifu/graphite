//! Shared application state owned by the UI layer.

use std::{path::PathBuf, sync::Arc};

use pg_history::DocumentHistory;
use pg_interaction::{Selection, ToolKind, ToolState, dispatch_action};
use pg_model::{ActorId, Camera, Command, Document, DocumentId, PluginRegistry, Transaction};
use pg_storage::{DocumentStore, FileSystemStore};

const STORE_DIRECTORY: &str = "graphite-documents";

/// Creation tools owned by the UI layer (core crates stay GUI-free).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CreateKind {
    #[default]
    None,
    Rect,
    Ellipse,
}

/// Screen pixels panned per second while a pan key is held.
const PAN_SPEED: f64 = 600.0;

/// Canvas pan keys (W/A/S/D) that are currently held down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PanKeys {
    up: bool,
    left: bool,
    down: bool,
    right: bool,
}

impl PanKeys {
    /// Record a press or release of `key`, returning whether it is a pan key.
    pub fn set(&mut self, key: &str, pressed: bool) -> bool {
        let direction = match key {
            "w" | "W" => &mut self.up,
            "a" | "A" => &mut self.left,
            "s" | "S" => &mut self.down,
            "d" | "D" => &mut self.right,
            _ => return false,
        };
        *direction = pressed;
        true
    }

    /// Forget every held key.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_idle(&self) -> bool {
        !self.up && !self.left && !self.down && !self.right
    }

    /// Screen-space pan for `seconds` of held keys. The view follows the keys
    /// (`W` looks up, `D` looks right) and opposite keys cancel out.
    pub fn delta(&self, seconds: f64) -> pg_model::Vector2D {
        let horizontal = i32::from(self.left) - i32::from(self.right);
        let vertical = i32::from(self.up) - i32::from(self.down);
        pg_model::Vector2D::from_f64(
            f64::from(horizontal) * PAN_SPEED * seconds,
            f64::from(vertical) * PAN_SPEED * seconds,
        )
    }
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
    pub grid_visible: bool,
    pub panning: bool,
    pub last_screen: Option<(f32, f32)>,
    pub pan_keys: PanKeys,
    /// Whether the canvas is running its frame-by-frame keyboard pan loop.
    pub pan_loop_active: bool,
    pub cursor_world: (f64, f64),
    pub document_title: String,
    pub dirty: bool,
}

impl AppState {
    pub fn new() -> Self {
        let (document, plugins) = seed_document();
        let actor = ActorId::from_u128(1);
        Self {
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
            grid_visible: true,
            panning: false,
            last_screen: None,
            pan_keys: PanKeys::default(),
            pan_loop_active: false,
            cursor_world: (0.0, 0.0),
            document_title: "Untitled".into(),
            dirty: false,
        }
    }

    pub fn set_viewport(&mut self, width: f32, height: f32) {
        if width > 0.0 && height > 0.0 {
            self.viewport = (width, height);
        }
    }

    pub fn screen_to_world(&self, x: f32, y: f32) -> pg_model::Point2D {
        self.camera.screen_to_world(
            pg_model::Point2D::from_f64(x as f64, y as f64),
            pg_model::Size2D::from_f64(self.viewport.0 as f64, self.viewport.1 as f64),
        )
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
        match self.store.save(&self.document) {
            Ok(()) => {
                self.dirty = false;
                log::info!(target: "graphite", "saved {}", self.document_title);
            }
            Err(error) => log::error!(target: "graphite", "save failed: {error}"),
        }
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
            Ok(O::Save) | Ok(O::SaveAs) => self.save(),
            Ok(O::None) => {}
            Err(error) => log::warn!(target: "graphite", "action {action} failed: {error}"),
        }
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

/// Display name of a node kind registered by [`seed_document`].
pub fn kind_name(kind: pg_model::KindId) -> &'static str {
    match kind.get().as_u128() {
        1 => "Rectangle",
        2 => "Ellipse",
        3 => "Text",
        _ => "Node",
    }
}

fn seed_document() -> (Document, PluginRegistry) {
    use pg_model::{
        AttrValue, ComponentSchema, Decision, FieldDef, FieldType, KindId, Plugin, Policy,
        Principal, PrincipalKind, RenderDescriptor,
    };

    struct ShapePlugin;
    impl Plugin for ShapePlugin {
        fn id(&self) -> &str {
            "builtin-shape"
        }
        fn node_kinds(&self) -> Vec<KindId> {
            vec![
                KindId::from_u128(1),
                KindId::from_u128(2),
                KindId::from_u128(3),
            ]
        }
        fn component_schemas(&self) -> Vec<ComponentSchema> {
            vec![ComponentSchema {
                id: pg_model::ComponentId::from_u128(1),
                kind: KindId::from_u128(1),
                version: 1,
                fields: vec![FieldDef {
                    name: "label".into(),
                    field_type: FieldType::Str,
                    required: false,
                }],
            }]
        }
        fn render(&self, view: &pg_model::NodeView) -> Option<RenderDescriptor> {
            let kind = view.kind;
            if kind == KindId::from_u128(2) {
                Some(RenderDescriptor::Ellipse {
                    fill: Some(pg_model::Color::rgba(140, 70, 120, 255)),
                    stroke: Some(pg_model::Stroke {
                        color: pg_model::Color::rgba(200, 130, 180, 255),
                        width: 2,
                    }),
                })
            } else if kind == KindId::from_u128(3) {
                Some(RenderDescriptor::Text {
                    body: view
                        .attributes
                        .get("label")
                        .and_then(|value| match value {
                            pg_model::AttrValue::Str(text) => Some(text.clone()),
                            _ => None,
                        })
                        .unwrap_or_else(|| "Text".into()),
                    size: 18,
                    color: pg_model::Color::rgba(230, 230, 235, 255),
                })
            } else {
                Some(RenderDescriptor::Rect {
                    corner_radius: 6,
                    fill: Some(pg_model::Color::rgba(45, 90, 140, 255)),
                    stroke: Some(pg_model::Stroke {
                        color: pg_model::Color::rgba(90, 150, 210, 255),
                        width: 2,
                    }),
                })
            }
        }
    }

    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    document.set_local_actor(actor);
    let mut principal = Principal::new(actor, PrincipalKind::Agent);
    principal
        .attributes
        .insert("role", AttrValue::Str("editor".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "allow".into(),
        effect: Decision::Allow,
        resource: pg_model::Attributes::new(),
        actor: pg_model::Attributes::new(),
        actions: vec![pg_model::Action::Create, pg_model::Action::Write],
    });

    let mut plugins = PluginRegistry::new();
    plugins.register(Box::new(ShapePlugin));
    (document, plugins)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holding_a_pan_key_moves_the_view_in_that_direction() {
        let mut state = AppState::new();
        let (start_x, start_y) = (
            state.camera.center.x.to_f64(),
            state.camera.center.y.to_f64(),
        );
        let step = PAN_SPEED * 0.25 / state.camera.scale.to_f64();

        state.pan_keys.set("w", true);
        state.camera.pan_by_screen_delta(state.pan_keys.delta(0.25));
        state.pan_keys.clear();
        state.pan_keys.set("d", true);
        state.camera.pan_by_screen_delta(state.pan_keys.delta(0.25));

        // The view follows the keys: W looks up, D looks right.
        let (end_x, end_y) = (
            state.camera.center.x.to_f64(),
            state.camera.center.y.to_f64(),
        );
        assert!((end_x - start_x - step).abs() < 1e-6);
        assert!((start_y - end_y - step).abs() < 1e-6);
    }

    #[test]
    fn opposite_pan_keys_cancel_out() {
        let mut state = AppState::new();
        let start = state.camera.center;
        assert!(!state.pan_keys.set("q", true));
        state.pan_keys.set("w", true);
        state.pan_keys.set("s", true);
        assert!(!state.pan_keys.is_idle());

        state.camera.pan_by_screen_delta(state.pan_keys.delta(1.0));

        assert_eq!(state.camera.center, start);
    }

    #[test]
    fn releasing_a_pan_key_stops_its_share_of_the_pan() {
        let mut keys = PanKeys::default();
        keys.set("a", true);
        keys.set("d", true);
        keys.set("d", false);

        // Only A is left, so the delta pushes the view left.
        assert!(keys.delta(1.0).x.to_f64() > 0.0);
        keys.set("a", false);
        assert!(keys.is_idle());
    }

    #[test]
    fn double_click_drops_one_default_sized_shape_centred_on_the_point() {
        let mut state = AppState::new();
        state.set_create_kind(CreateKind::Rect);
        let before = state.document.nodes().len();

        state.create_shape_at(pg_model::Point2D::from_f64(300.0, 120.0));

        assert_eq!(state.document.nodes().len(), before + 1);
        let created = state
            .document
            .roots()
            .last()
            .and_then(|id| state.document.nodes().get(*id))
            .expect("the new shape is appended to the roots");
        assert_eq!(created.kind, pg_model::KindId::from_u128(1));
        assert_eq!(
            created.transform.position.x.to_f64(),
            300.0 - DEFAULT_SHAPE_SIZE.0 / 2.0
        );
        assert_eq!(
            created.transform.position.y.to_f64(),
            120.0 - DEFAULT_SHAPE_SIZE.1 / 2.0
        );
        assert_eq!(created.transform.size.width.to_f64(), DEFAULT_SHAPE_SIZE.0);
        assert_eq!(created.transform.size.height.to_f64(), DEFAULT_SHAPE_SIZE.1);
    }

    #[test]
    fn a_create_press_only_draws_a_shape_once_it_is_dragged() {
        let mut state = AppState::new();
        state.set_create_kind(CreateKind::Rect);
        let before = state.document.nodes().len();
        let pressed = pg_model::Point2D::from_f64(40.0, 50.0);

        // The first click of a double-click: released where it was pressed.
        state.create_start = Some(pressed);
        state.finish_create_drag(pressed);
        assert_eq!(state.document.nodes().len(), before);
        assert!(state.create_start.is_none());

        state.create_start = Some(pressed);
        state.finish_create_drag(pg_model::Point2D::from_f64(240.0, 150.0));
        assert_eq!(state.document.nodes().len(), before + 1);
    }

    #[test]
    fn the_create_click_threshold_is_measured_in_screen_pixels() {
        let mut state = AppState::new();
        state.set_create_kind(CreateKind::Rect);
        let before = state.document.nodes().len();
        let pressed = pg_model::Point2D::from_f64(0.0, 0.0);
        let barely_moved = pg_model::Point2D::from_f64(3.0, 0.0);

        // Three screen pixels at 100% zoom is still a click...
        state.create_start = Some(pressed);
        state.finish_create_drag(barely_moved);
        assert_eq!(state.document.nodes().len(), before);

        // ...but six screen pixels once zoomed in is a drag.
        state.camera.scale = pg_model::Fixed::from_f64(2.0);
        state.create_start = Some(pressed);
        state.finish_create_drag(barely_moved);
        assert_eq!(state.document.nodes().len(), before + 1);
    }
}
