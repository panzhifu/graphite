use gpui_kit::component::input::Textarea;
use gpui_kit::*;
use pg_geometry::{Point2D, Size2D, Vector2D};
use pg_render::graph_view;

use crate::app_state::AppState;
use crate::input::{movement_key, pointer_position};
use crate::title_bar::render_title_bar;

impl Render for AppState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.camera.set_viewport(Size2D::new(
            viewport.width.as_f32(),
            viewport.height.as_f32(),
        ));

        let movement_delta = self.movement_keys.screen_delta(self.config.wasd_speed);
        if movement_delta.length_squared() > 0.0 {
            self.camera.pan_by_screen_delta(movement_delta);
            window.request_animation_frame();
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
                    .child(
                        Textarea::new(&edit.input)
                            .appearance(false)
                            .bordered(false)
                            .w_full()
                            .h_full(),
                    )
                    .into_any_element(),
            )
        });

        let eraser_overlay = if self.eraser.armed {
            self.eraser.last_screen.map(|position| {
                div()
                    .absolute()
                    .left(px(position.x - 14.0))
                    .top(px(position.y - 14.0))
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded_full()
                    .border_1()
                    .border_color(hsla(0.0, 0.82, 0.55, 0.95))
                    .bg(hsla(0.0, 0.82, 0.55, 0.16))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(8.0))
                            .h(px(8.0))
                            .rounded_full()
                            .bg(hsla(0.0, 0.82, 0.50, 0.95)),
                    )
                    .into_any_element()
            })
        } else {
            None
        };

        let mut root = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .key_context("Canvas")
            .on_action(cx.listener(Self::add_node_action))
            .on_action(cx.listener(Self::create_child_node_action))
            .on_action(cx.listener(Self::create_sibling_node_action))
            .on_action(cx.listener(Self::move_node_up_action))
            .on_action(cx.listener(Self::move_node_down_action))
            .on_action(cx.listener(Self::move_node_left_action))
            .on_action(cx.listener(Self::move_node_right_action))
            .on_action(cx.listener(Self::edit_node_action))
            .on_action(cx.listener(Self::toggle_theme_action))
            .on_action(cx.listener(Self::open_project_action))
            .on_action(cx.listener(Self::save_project_action))
            .on_action(cx.listener(Self::save_project_as_action))
            .on_action(cx.listener(Self::reset_camera_action))
            .on_action(cx.listener(Self::zoom_to_fit_action))
            .on_action(cx.listener(Self::undo_action))
            .on_action(cx.listener(Self::redo_action))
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.editing_node.is_some() {
                        return;
                    }

                    let world_position = this.world_position(event.position);

                    if let Some(id) = this.graph.node_at(world_position) {
                        if event.modifiers.shift {
                            this.start_edge_draft(id, world_position);
                            cx.notify();
                            return;
                        }

                        this.selected_node = Some(id);
                        if event.click_count >= 2 {
                            this.dragging_node = None;
                            this.begin_text_edit(id, window, cx);
                            return;
                        }

                        this.begin_node_drag(id, world_position);
                    } else {
                        this.selected_node = None;
                        this.dragging_node = None;
                        if event.click_count >= 2 {
                            this.add_node_at(world_position);
                        }
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.panning = true;
                    this.last_pointer = Some(pointer_position(event.position));
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.editing_node.is_some() {
                        return;
                    }

                    window.prevent_default();
                    cx.stop_propagation();

                    let screen_position = pointer_position(event.position);
                    let world_position = this.world_position(event.position);

                    this.begin_erase_gesture(screen_position, world_position);
                    this.delete_node_at(world_position);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.editing_node.is_some() {
                    return;
                }

                if this.edge_draft.is_some() {
                    this.update_edge_draft(this.world_position(event.position));
                    cx.notify();
                    return;
                }

                if this.eraser.pressed {
                    let screen_position = pointer_position(event.position);
                    let world_position = this.camera.view_to_world(screen_position);
                    this.eraser.last_screen = Some(screen_position);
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
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if this.edge_draft.is_some() {
                        this.finish_edge_draft(this.world_position(event.position));
                        cx.notify();
                        return;
                    }

                    this.finish_node_drag();
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.finish_node_drag();
                    this.edge_draft = None;
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.end_erase_gesture();
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.end_erase_gesture();
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.panning = false;
                    this.last_pointer = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.panning = false;
                    this.last_pointer = None;
                    cx.notify();
                }),
            )
            .child(graph_view(
                &self.camera,
                &self.graph,
                self.selected_node,
                self.editing_node.as_ref().map(|edit| edit.node_id),
                self.config.theme,
                self.edge_draft
                    .as_ref()
                    .map(|draft| (draft.from, draft.end)),
            ));

        if let Some(overlay) = editing_overlay {
            root = root.child(overlay);
        }

        let root = root.child(render_title_bar(
            self.config.theme,
            cx.listener(Self::toggle_theme_click),
        ));

        if let Some(overlay) = eraser_overlay {
            root.child(overlay)
        } else {
            root
        }
    }
}
