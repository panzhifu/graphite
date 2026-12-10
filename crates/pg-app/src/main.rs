mod title_bar;

use std::time::{Duration, Instant};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use pg_camera::Camera;
use pg_geometry::{Point2D, Size2D, Vector2D};
use pg_model::{Graph, NodeId};
use pg_render::graph_view;
use pg_shortcuts::{
    is_movement_key, register_default_shortcuts, AddNode, CancelInteraction, MovementKeys,
    ResetCamera, ZoomToFit,
};
use title_bar::render_title_bar;

const WASD_SPEED: f32 = 12.0;
const ERASE_HOLD: Duration = Duration::from_millis(250);

struct TextEdit {
    node_id: NodeId,
    input: Entity<InputState>,
    _events: Subscription,
}

struct EraseState {
    pressed: bool,
    armed: bool,
    started_at: Instant,
    last_world: Option<Point2D>,
}

impl EraseState {
    fn new() -> Self {
        Self {
            pressed: false,
            armed: false,
            started_at: Instant::now(),
            last_world: None,
        }
    }
}

struct AppState {
    graph: Graph,
    camera: Camera,
    focus_handle: FocusHandle,
    panning: bool,
    last_pointer: Option<Point2D>,
    movement_keys: MovementKeys,
    selected_node: Option<NodeId>,
    dragging_node: Option<(NodeId, Vector2D)>,
    editing_node: Option<TextEdit>,
    eraser: EraseState,
}

impl AppState {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            graph: Graph::new(),
            camera: Camera::new(),
            focus_handle: cx.focus_handle(),
            panning: false,
            last_pointer: None,
            movement_keys: MovementKeys::new(),
            selected_node: None,
            dragging_node: None,
            editing_node: None,
            eraser: EraseState::new(),
        }
    }

    fn add_node_at(&mut self, world_position: Point2D) {
        let label = format!("新想法 {}", self.graph.node_count() + 1);
        let id = self.graph.add_text_node(world_position, label);
        self.selected_node = Some(id);
    }

    fn add_node_action(&mut self, _: &AddNode, _: &mut Window, cx: &mut Context<Self>) {
        let viewport = self.camera.viewport_size();
        let center = self
            .camera
            .view_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
        self.add_node_at(center);
        cx.notify();
    }

    fn reset_camera_action(&mut self, _: &ResetCamera, _: &mut Window, cx: &mut Context<Self>) {
        self.camera.reset();
        cx.notify();
    }

    fn zoom_to_fit_action(&mut self, _: &ZoomToFit, _: &mut Window, cx: &mut Context<Self>) {
        match self.graph.bounding_rect() {
            Some(bounds) => self.camera.zoom_to_fit(bounds),
            None => self.camera.reset(),
        }
        cx.notify();
    }

    fn begin_text_edit(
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

        let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
        let events = cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
            match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let value = input.read(cx).value().to_string();
                    this.commit_text_edit(id, value, window, cx);
                }
                InputEvent::Change | InputEvent::Focus => {}
            }
        });

        let focus_handle = input.read(cx).focus_handle(cx);
        self.editing_node = Some(TextEdit {
            node_id: id,
            input,
            _events: events,
        });
        window.focus(&focus_handle, cx);
        cx.notify();
    }

    fn commit_text_edit(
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

        let _ = self.graph.set_node_text(id, text);
        self.editing_node = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn delete_node_at(&mut self, world_position: Point2D) -> bool {
        let Some(id) = self.graph.node_at(world_position) else {
            return false;
        };

        self.graph.remove_node(id);

        if self.selected_node == Some(id) {
            self.selected_node = None;
        }
        if self.dragging_node.map(|(node_id, _)| node_id) == Some(id) {
            self.dragging_node = None;
        }
        if self.editing_node.as_ref().map(|edit| edit.node_id) == Some(id) {
            self.editing_node = None;
        }

        true
    }

    fn reset_eraser(&mut self) {
        self.eraser.pressed = false;
        self.eraser.armed = false;
        self.eraser.last_world = None;
    }

    fn cancel_interaction_action(
        &mut self,
        _: &CancelInteraction,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panning = false;
        self.last_pointer = None;
        self.movement_keys.clear();
        self.dragging_node = None;
        self.selected_node = None;
        self.editing_node = None;
        self.reset_eraser();
        cx.notify();
    }

    fn world_position(&self, screen: Point<Pixels>) -> Point2D {
        self.camera.view_to_world(pointer_position(screen))
    }
}

fn movement_key(key: &str) -> Option<char> {
    key.chars()
        .next()
        .filter(|key| is_movement_key(*key))
        .map(|key| key.to_ascii_lowercase())
}

fn pointer_position(position: Point<Pixels>) -> Point2D {
    Point2D::new(position.x.as_f32(), position.y.as_f32())
}

impl Render for AppState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.camera.set_viewport(Size2D::new(
            viewport.width.as_f32(),
            viewport.height.as_f32(),
        ));

        let movement_delta = self.movement_keys.screen_delta(WASD_SPEED);
        if movement_delta.length_squared() > 0.0 {
            self.camera.pan_by_screen_delta(movement_delta);
            window.request_animation_frame();
        }

        if self.eraser.pressed && !self.eraser.armed {
            if self.eraser.started_at.elapsed() >= ERASE_HOLD {
                self.eraser.armed = true;
                if let Some(world_position) = self.eraser.last_world {
                    self.delete_node_at(world_position);
                }
            } else {
                window.request_animation_frame();
            }
        }

        let editing_overlay = self.editing_node.as_ref().and_then(|edit| {
            let node = self.graph.node(edit.node_id)?;
            let view = self
                .camera
                .world_to_view(Point2D::new(node.position.x, node.position.y));
            let width = (node.size.width * self.camera.scale()).max(1.0);
            let height = (node.size.height * self.camera.scale()).max(1.0);

            Some(
                div()
                    .absolute()
                    .left(px(view.x))
                    .top(px(view.y))
                    .w(px(width))
                    .h(px(height))
                    .child(Input::new(&edit.input).w_full().h_full())
                    .into_any_element(),
            )
        });

        let mut root = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .key_context("Canvas")
            .on_action(cx.listener(Self::add_node_action))
            .on_action(cx.listener(Self::reset_camera_action))
            .on_action(cx.listener(Self::zoom_to_fit_action))
            .on_action(cx.listener(Self::cancel_interaction_action))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.editing_node.is_some() || event.keystroke.modifiers.modified() {
                    return;
                }
                let Some(key) = movement_key(&event.keystroke.key) else {
                    return;
                };
                this.movement_keys.press(key);
                cx.notify();
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                if this.editing_node.is_some() {
                    return;
                }
                if let Some(key) = movement_key(&event.keystroke.key) {
                    this.movement_keys.release(key);
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                if this.editing_node.is_some() {
                    return;
                }
                let scroll_y = match event.delta {
                    ScrollDelta::Lines(delta) => delta.y,
                    ScrollDelta::Pixels(delta) => delta.y.as_f32() / 16.0,
                };
                if scroll_y == 0.0 {
                    return;
                }

                let factor = if scroll_y > 0.0 { 0.9 } else { 1.1 };
                this.camera
                    .zoom_at_screen(pointer_position(event.position), factor);
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, window, cx| {
                if this.editing_node.is_some() {
                    return;
                }

                let world_position = this.world_position(event.position);

                if let Some(id) = this.graph.node_at(world_position) {
                    this.selected_node = Some(id);
                    if event.click_count >= 2 {
                        this.dragging_node = None;
                        this.begin_text_edit(id, window, cx);
                        return;
                    }

                    let node_position = this.graph.node(id).unwrap().position;
                    this.dragging_node = Some((id, node_position - world_position));
                } else {
                    this.selected_node = None;
                    this.dragging_node = None;
                    if event.click_count >= 2 {
                        this.add_node_at(world_position);
                    }
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.panning = true;
                this.last_pointer = Some(pointer_position(event.position));
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, event: &MouseDownEvent, window, cx| {
                if this.editing_node.is_some() {
                    return;
                }

                window.prevent_default();
                cx.stop_propagation();

                this.eraser.pressed = true;
                this.eraser.armed = false;
                this.eraser.started_at = Instant::now();
                this.eraser.last_world = Some(this.world_position(event.position));
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.editing_node.is_some() {
                    return;
                }

                if this.eraser.pressed {
                    let world_position = this.world_position(event.position);
                    this.eraser.last_world = Some(world_position);
                    if this.eraser.armed {
                        this.delete_node_at(world_position);
                    }
                    cx.notify();
                    return;
                }

                if let Some((id, offset)) = this.dragging_node {
                    let world_position = this.world_position(event.position);
                    let _ = this.graph.set_node_position(id, world_position + offset);
                    cx.notify();
                    return;
                }

                if !this.panning {
                    return;
                }

                let current = pointer_position(event.position);
                if let Some(last) = this.last_pointer {
                    this.camera
                        .pan_by_screen_delta(Vector2D::new(current.x - last.x, current.y - last.y));
                }
                this.last_pointer = Some(current);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                this.dragging_node = None;
                cx.notify();
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                this.dragging_node = None;
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Right, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                this.reset_eraser();
                cx.notify();
            }))
            .on_mouse_up_out(MouseButton::Right, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                this.reset_eraser();
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                this.panning = false;
                this.last_pointer = None;
                cx.notify();
            }))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                this.panning = false;
                this.last_pointer = None;
                cx.notify();
            }))
            .child(graph_view(
                &self.camera,
                &self.graph,
                self.selected_node,
                self.editing_node.as_ref().map(|edit| edit.node_id),
            ));

        if let Some(overlay) = editing_overlay {
            root = root.child(overlay);
        }

        root.child(render_title_bar())
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            register_default_shortcuts(cx);

            let options = WindowOptions {
                window_min_size: None,
                ..TitleBar::window_options()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                let view = cx.new(|cx| AppState::new(cx));
                let focus_handle = view.read(cx).focus_handle.clone();
                window.focus(&focus_handle, cx);
                view
            })
            .detach();
        });
}
