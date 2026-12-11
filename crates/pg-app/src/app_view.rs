use gpui_base::v_flex;
use gpui_kit::component::input::Textarea;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use pg_geometry::{Point2D, Rect, Size2D};
use pg_render::graph_view;

use crate::agent_panel::render_agent_panel;
use crate::app_state::AppState;
use crate::input::TITLE_ROW_HEIGHT;
use crate::settings_view::render_settings;
use crate::theme;
use crate::title_bar::render_title_bar;

impl AppState {
    pub(crate) fn attach_dock_center(&self, window: &mut Window, cx: &mut Context<Self>) {
        let app = cx.entity().downgrade();
        let dock = self.file_dock.clone();
        dock.update(cx, |dock, cx| dock.attach_center(app, window, cx));
    }

    pub(crate) fn render_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport = window.viewport_size();
        if let Some(bounds) = self.canvas_bounds.get()
            && !bounds.size.is_empty()
        {
            self.runtime.set_viewport(bounds.size);
        } else {
            let canvas_height = (viewport.height.as_f32() - TITLE_ROW_HEIGHT).max(0.0);
            self.runtime
                .set_viewport(Size2D::new(viewport.width.as_f32(), canvas_height));
        }

        let speed = self.config.wasd_speed;
        let movement_delta = self.movement_keys.screen_delta(speed);
        if movement_delta.length_squared() > 0.0 {
            self.runtime.pan_by_screen_delta(movement_delta);
            window.request_animation_frame();
        }

        let mut canvas = div()
            .key_context("Canvas")
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if !event.keystroke.modifiers.modified() {
                    this.on_key_down(&event.keystroke.key, cx);
                }
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                this.on_key_up(&event.keystroke.key, cx);
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let scroll_y = match event.delta {
                    ScrollDelta::Lines(delta) => delta.y,
                    ScrollDelta::Pixels(delta) => delta.y.as_f32() / 16.0,
                };
                this.on_scroll(event.position, scroll_y, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.on_left_down(event, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.on_middle_down(event, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.on_right_down(event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.on_mouse_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    this.on_left_up(event, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.on_left_up_out(cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.on_right_up(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.on_right_up(cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.on_middle_up(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.on_middle_up(cx);
                }),
            );

        {
            let canvas_bounds = self.canvas_bounds.clone();
            canvas = canvas.child(
                gpui_kit::canvas(
                    move |bounds, window, _| {
                        let next = Rect::new(
                            Point2D::new(bounds.origin.x.as_f32(), bounds.origin.y.as_f32()),
                            Size2D::new(bounds.size.width.as_f32(), bounds.size.height.as_f32()),
                        );
                        if canvas_bounds.get() != Some(next) {
                            canvas_bounds.set(Some(next));
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );

            let doc = self.active_doc();
            canvas = canvas.child(graph_view(
                self.runtime.camera(),
                self.runtime.graph(),
                doc.selected_node,
                doc.editing_node.as_ref().map(|edit| edit.node_id),
                theme::canvas_palette(cx),
                doc.edge_draft.as_ref().map(|draft| (draft.from, draft.end)),
            ));
        }

        if let Some(edit) = self.active_doc().editing_node.as_ref()
            && let Some(node) = self.runtime.node(edit.node_id)
        {
            let view = self
                .runtime
                .world_to_screen(Point2D::new(node.position.x, node.position.y));
            let width = (node.size.width * self.runtime.camera().scale()).max(1.0);
            let height = (node.size.height * self.runtime.camera().scale()).max(1.0);

            canvas = canvas.child(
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
                    ),
            );
        }

        if self.active_doc().eraser.armed
            && let Some(position) = self.active_doc().eraser.last_screen
        {
            canvas = canvas.child(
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
                    ),
            );
        }

        gpui_base::h_flex()
            .size_full()
            .min_h(px(0.0))
            .child(canvas)
            .child(render_agent_panel(self, cx))
            .into_any_element()
    }
}

impl Render for AppState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dock = self.file_dock.clone();

        v_flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .key_context("App")
            .on_action(cx.listener(Self::add_node_action))
            .on_action(cx.listener(Self::create_child_node_action))
            .on_action(cx.listener(Self::create_sibling_node_action))
            .on_action(cx.listener(Self::new_tab_action))
            .on_action(cx.listener(Self::close_tab_action))
            .on_action(cx.listener(Self::next_tab_action))
            .on_action(cx.listener(Self::previous_tab_action))
            .on_action(cx.listener(Self::move_node_up_action))
            .on_action(cx.listener(Self::move_node_down_action))
            .on_action(cx.listener(Self::move_node_left_action))
            .on_action(cx.listener(Self::move_node_right_action))
            .on_action(cx.listener(Self::edit_node_action))
            .on_action(cx.listener(Self::delete_selected_node_action))
            .on_action(cx.listener(Self::toggle_theme_action))
            .on_action(cx.listener(Self::toggle_language_action))
            .on_action(cx.listener(Self::open_project_action))
            .on_action(cx.listener(Self::save_project_action))
            .on_action(cx.listener(Self::save_project_as_action))
            .on_action(cx.listener(Self::reset_camera_action))
            .on_action(cx.listener(Self::zoom_to_fit_action))
            .on_action(cx.listener(Self::undo_action))
            .on_action(cx.listener(Self::redo_action))
            .on_action(cx.listener(Self::cancel_interaction_action))
            .on_action(cx.listener(Self::run_agent_action))
            .on_action(cx.listener(Self::toggle_settings_action))
            .child(render_title_bar(self, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(dock.read(cx).area.clone()),
            )
            .when(self.settings_open, |this| {
                this.child(render_settings(self, window, cx))
            })
    }
}
