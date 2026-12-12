//! GPUI canvas view: renders the document's render tree and handles basic
//! pointer interaction. Kept in the app layer so core crates stay GUI-free.

use std::sync::Arc;

use crate::actions;
use gpui_kit::*;
use pg_interaction::{Selection, ToolState};
use pg_model::{
    ActorId, AttrValue, Camera, Command, ComponentId, ComponentSchema, Decision, Document,
    DocumentId, EventId, FieldDef, FieldType, KindId, NodeId, Plugin, PluginRegistry, Policy,
    Principal, PrincipalKind, RenderDescriptor, ResolvedCommand, Revision, Transaction,
    TransactionId, Transform2D,
};

pub struct CanvasView {
    document: Document,
    camera: Camera,
    plugins: Arc<PluginRegistry>,
    selection: Selection,
    tool: ToolState,
    actor: ActorId,
    panning: bool,
    last_screen: Option<(f32, f32)>,
    viewport: (f32, f32),
    focus_handle: FocusHandle,
}

struct ShapePlugin;
impl Plugin for ShapePlugin {
    fn id(&self) -> &str {
        "builtin-shape"
    }
    fn node_kinds(&self) -> Vec<KindId> {
        vec![KindId::from_u128(1)]
    }
    fn component_schemas(&self) -> Vec<ComponentSchema> {
        vec![ComponentSchema {
            id: ComponentId::from_u128(1),
            kind: KindId::from_u128(1),
            version: 1,
            fields: vec![FieldDef {
                name: "label".into(),
                field_type: FieldType::Str,
                required: false,
            }],
        }]
    }
    fn render(&self, _view: &pg_model::NodeView) -> Option<RenderDescriptor> {
        Some(RenderDescriptor::Rect {
            corner_radius: 6,
            fill: Some(pg_model::Color::rgba(45, 90, 140, 255)),
            stroke: None,
        })
    }
}

impl CanvasView {
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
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

        let tx = TransactionId::from_u128(1);
        let nodes = [
            (NodeId::from_u128(1), 60.0, 60.0, 180.0, 110.0),
            (NodeId::from_u128(2), 300.0, 120.0, 180.0, 110.0),
            (NodeId::from_u128(3), 160.0, 280.0, 180.0, 110.0),
        ];
        let commands: Vec<_> = nodes
            .iter()
            .enumerate()
            .map(|(index, (id, x, y, w, h))| {
                Command::new(
                    EventId::new(),
                    tx,
                    actor,
                    Revision::new(index as u64 + 1, actor),
                    vec![],
                    ResolvedCommand::AddNode {
                        id: *id,
                        kind: KindId::from_u128(1),
                        parent: None,
                        position: index as u8,
                        transform: Transform2D::at(*x, *y, *w, *h),
                    },
                )
            })
            .collect();
        document
            .commit(Transaction::new(tx, actor, commands))
            .expect("seed nodes commit");

        let mut plugins = PluginRegistry::new();
        plugins.register(Box::new(ShapePlugin));
        let _ = plugins.component_schemas();

        Self {
            document,
            camera: Camera::default(),
            plugins: Arc::new(plugins),
            selection: Selection::new(),
            tool: ToolState::new(),
            actor,
            panning: false,
            last_screen: None,
            viewport: (800.0, 600.0),
            focus_handle: cx.focus_handle(),
        }
    }

    fn screen_to_world(&self, x: f32, y: f32) -> pg_model::Point2D {
        self.camera.screen_to_world(
            pg_model::Point2D::from_f64(x as f64, y as f64),
            pg_model::Size2D::from_f64(self.viewport.0 as f64, self.viewport.1 as f64),
        )
    }

    fn screen_point(event: &MouseMoveEvent) -> (f32, f32) {
        (event.position.x.as_f32(), event.position.y.as_f32())
    }

    /// Execute an action id through the shared dispatch layer.
    fn run_action(&mut self, action: &str) {
        use pg_interaction::ActionOutcome;
        let mut seq = 0u64;
        let outcome = pg_interaction::dispatch_action(
            action,
            &self.document,
            &self.selection,
            self.actor,
            TransactionId::new(),
            &mut seq,
        );
        match outcome {
            Ok(ActionOutcome::Commands(commands)) => {
                if let Some(first) = commands.first() {
                    let tx = first.transaction;
                    let _ = self
                        .document
                        .commit(Transaction::new(tx, self.actor, commands));
                }
            }
            Ok(ActionOutcome::SetSelection(ids)) => self.selection.set(ids),
            Ok(ActionOutcome::Zoom(factor)) => {
                let viewport =
                    pg_model::Size2D::from_f64(self.viewport.0 as f64, self.viewport.1 as f64);
                self.camera.zoom_at_screen(
                    pg_model::Point2D::from_f64(400.0, 300.0),
                    factor,
                    viewport,
                );
            }
            Ok(ActionOutcome::Undo)
            | Ok(ActionOutcome::Redo)
            | Ok(ActionOutcome::Save)
            | Ok(ActionOutcome::SaveAs)
            | Ok(ActionOutcome::None) => {
                log::info!(target: "graphite", "action {} dispatched (host integration pending)", action);
            }
            Err(error) => {
                log::warn!(target: "graphite", "action {} failed: {}", action, error);
            }
        }
    }
}

impl Render for CanvasView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let camera = self.camera.clone();
        let plugins = Arc::clone(&self.plugins);
        let document = self.document.clone();
        let selected: Vec<NodeId> = self.selection.ids().collect();
        let focus_handle = self.focus_handle.clone();

        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&focus_handle)
            .on_action(cx.listener(|this, _: &actions::DeleteSelection, _, cx| {
                this.run_action(pg_interaction::action_names::DELETE);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SelectAll, _, cx| {
                this.run_action(pg_interaction::action_names::SELECT_ALL);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::Undo, _, cx| {
                this.run_action(pg_interaction::action_names::UNDO);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::Redo, _, cx| {
                this.run_action(pg_interaction::action_names::REDO);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ZoomIn, _, cx| {
                this.run_action(pg_interaction::action_names::ZOOM_IN);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ZoomOut, _, cx| {
                this.run_action(pg_interaction::action_names::ZOOM_OUT);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SaveDocument, _, cx| {
                this.run_action(pg_interaction::action_names::SAVE);
                cx.notify();
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let delta = match event.delta {
                    ScrollDelta::Lines(delta) => delta.y,
                    ScrollDelta::Pixels(delta) => delta.y.as_f32() / 16.0,
                };
                if delta != 0.0 {
                    let factor = if delta > 0.0 { 0.9 } else { 1.1 };
                    let pointer = (event.position.x.as_f32(), event.position.y.as_f32());
                    this.camera.zoom_at_screen(
                        pg_model::Point2D::from_f64(pointer.0 as f64, pointer.1 as f64),
                        pg_model::Fixed::from_f64(factor),
                        pg_model::Size2D::from_f64(this.viewport.0 as f64, this.viewport.1 as f64),
                    );
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let world =
                        this.screen_to_world(event.position.x.as_f32(), event.position.y.as_f32());
                    let additive = event.modifiers.shift;
                    let _ = this.tool.pointer_down(
                        &this.document,
                        &mut this.selection,
                        world,
                        additive,
                    );
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.panning = true;
                    this.last_screen = Some((event.position.x.as_f32(), event.position.y.as_f32()));
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let current = Self::screen_point(event);
                if this.panning {
                    if let Some(last) = this.last_screen {
                        let dx = current.0 - last.0;
                        let dy = current.1 - last.1;
                        this.camera
                            .pan_by_screen_delta(pg_model::Vector2D::from_f64(
                                dx as f64, dy as f64,
                            ));
                    }
                    this.last_screen = Some(current);
                }
                let world = this.screen_to_world(current.0, current.1);
                let _ = this.tool.pointer_move(world);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| {
                    this.panning = false;
                    this.last_screen = None;
                    this.tool.cancel();
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    let world =
                        this.screen_to_world(event.position.x.as_f32(), event.position.y.as_f32());
                    let mut sequence = 0u64;
                    let outcome = this.tool.pointer_up(
                        &this.document,
                        &mut this.selection,
                        world,
                        this.actor,
                        TransactionId::new(),
                        &mut sequence,
                    );
                    if let pg_interaction::ToolOutcome::Commands(commands) = outcome
                        && !commands.is_empty()
                    {
                        let tx = commands[0].transaction;
                        let _ = this
                            .document
                            .commit(Transaction::new(tx, this.actor, commands));
                    }
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |_bounds, _window, _cx| (camera, plugins, document, selected),
                    move |bounds, (camera, plugins, document, selected), window, _cx| {
                        let width = bounds.size.width.as_f32();
                        let height = bounds.size.height.as_f32();
                        window.paint_quad(fill(bounds, hsla(0.11, 0.12, 0.14, 1.0)));

                        let viewport = pg_model::Size2D::from_f64(width as f64, height as f64);
                        let tree = pg_model::build_render_tree_for_camera(
                            &document, &plugins, &camera, viewport,
                        );
                        for node in tree.visible() {
                            let Some(screen) = node.screen_bounds else {
                                continue;
                            };
                            let origin = point(
                                bounds.origin.x + px(screen.origin.x.to_f32()),
                                bounds.origin.y + px(screen.origin.y.to_f32()),
                            );
                            let size = size(
                                px(screen.size.width.to_f32().max(1.0)),
                                px(screen.size.height.to_f32().max(1.0)),
                            );
                            let quad = fill(
                                Bounds::new(origin, size),
                                if selected.contains(&node.id) {
                                    hsla(0.95, 0.65, 0.25, 1.0)
                                } else {
                                    hsla(0.25, 0.45, 0.7, 1.0)
                                },
                            );
                            window.paint_quad(quad);
                        }
                    },
                )
                .size_full(),
            )
    }
}
