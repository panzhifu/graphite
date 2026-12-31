use super::*;
use gpui_kit::{
    Context, IntoElement, Render, Window,
    component::{ActiveTheme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use std::time::Instant;

const MIN_CHAT_WIDTH: f32 = 240.;
const MIN_SIDE_WIDTH: f32 = 280.;
const MIN_CANVAS_WIDTH: f32 = 260.;
const RESIZE_HANDLE_WIDTH: f32 = 6.;

/// Resolve persisted/default card widths while always keeping enough room for
/// the employee canvas. Returns `(chat_width, side_width, canvas_width)`.
fn panel_widths(
    window_w: f32,
    side_default: f32,
    chat_default: f32,
    side_visible: bool,
    chat_visible: bool,
    chat_pref: Option<f32>,
    side_pref: Option<f32>,
) -> (f32, f32, f32) {
    let usable = (window_w - RAIL).max(1.);
    let handles = if chat_visible {
        RESIZE_HANDLE_WIDTH
    } else {
        0.
    } + if side_visible {
        RESIZE_HANDLE_WIDTH
    } else {
        0.
    };
    let budget = (usable - handles).max(1.);
    let min_canvas = MIN_CANVAS_WIDTH.min(budget * 0.25);
    let chat_floor = if chat_visible {
        MIN_CHAT_WIDTH.min(budget * 0.25)
    } else {
        0.
    };
    let max_side = (budget - min_canvas - chat_floor).max(1.);
    let side = if side_visible {
        let desired = side_pref.unwrap_or(side_default).max(0.);
        desired.clamp(MIN_SIDE_WIDTH.min(max_side), max_side)
    } else {
        0.
    };
    let max_chat = (budget - min_canvas - side).max(1.);
    let chat = if chat_visible {
        let desired = chat_pref.unwrap_or(chat_default).max(0.);
        desired.clamp(MIN_CHAT_WIDTH.min(max_chat), max_chat)
    } else {
        0.
    };
    let canvas = (budget - side - chat).max(1.);
    (chat, side, canvas)
}

impl EmployeeView {
    fn tasks_root(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let panel = self.task_panel.clone();
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(self.navigation(cx))
                    .when_some(panel, |row, panel| {
                        row.child(div().flex_1().min_w_0().h_full().child(panel))
                    }),
            )
            .into_any_element()
    }

    fn projects_root(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let window_w = window.viewport_size().width.as_f32();
        let diff_open = self.project_diff.is_some();
        let width = if diff_open {
            (window_w * 0.62).clamp(520., 1040.)
        } else {
            0.
        };
        let canvas = self.project_canvas.clone();
        let diff = self.project_diff.clone();
        let root = v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|view, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && view.project_diff.is_some() {
                    view.close_project_diff(cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(self.navigation(cx))
                    .when_some(canvas, |row, canvas| {
                        row.child(div().flex_1().min_w_0().h_full().child(canvas))
                    })
                    .when_some(diff, |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(panel),
                        )
                    }),
            );
        root.into_any_element()
    }
}

impl EmployeeView {
    fn resize_handle(
        &self,
        id: &'static str,
        target: ResizeTarget,
        width: f32,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = cx.theme().clone();
        let active = self.resize_drag.is_some_and(|drag| drag.target == target);
        let line_color = if active {
            theme.primary.alpha(0.7)
        } else {
            theme.border.alpha(0.55)
        };
        div()
            .id(id)
            .relative()
            .w(px(RESIZE_HANDLE_WIDTH))
            .h_full()
            .flex_shrink_0()
            .cursor(gpui_kit::CursorStyle::ResizeColumn)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &gpui_kit::MouseDownEvent, _, cx| {
                    view.resize_drag = Some(PanelResize {
                        target,
                        start_x: event.position.x.as_f32(),
                        start_width: width,
                    });
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .h_full()
                    .flex()
                    .justify_center()
                    .child(div().w(px(1.)).h_full().bg(line_color)),
            )
            .into_any_element()
    }

    fn finish_panel_resize(&mut self, cx: &mut Context<Self>) {
        self.resize_drag = None;
        let chat = self.config.company_ui.chat_width;
        let side = self.config.company_ui.side_width;
        let _ = pg_config::update(
            &pg_config::FileConfigStore::with_default_directory(),
            |config| {
                config.company_ui.chat_width = chat;
                config.company_ui.side_width = side;
            },
        );
        cx.notify();
    }
}

impl Render for EmployeeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.project_canvas.is_some() {
            return self.projects_root(window, cx);
        }
        if self.task_panel.is_some() {
            return self.tasks_root(window, cx);
        }
        let size = window.viewport_size();
        let window_w = size.width.as_f32();
        let narrow = window_w < 1100.;
        let side_panel_open = self.panel.is_some()
            || self.document_panel.is_some()
            || self.asset_panel.is_some()
            || self.skill_market_panel.is_some()
            || self.plugin_panel.is_some();
        let drawer = if side_panel_open {
            None
        } else {
            self.pilot.as_ref().and_then(pilot::Pilot::drawer)
        };
        self.last_window_width = window_w;
        let side_default = if side_panel_open {
            (window_w * 0.38).clamp(
                if narrow { 300. } else { 420. },
                if narrow { 420. } else { 520. },
            )
        } else if drawer.is_some() {
            (window_w * 0.32).clamp(if narrow { 280. } else { 320. }, 420.)
        } else {
            0.
        };
        #[cfg(feature = "agent")]
        let chat_active = self.chat.active();
        #[cfg(not(feature = "agent"))]
        let chat_active = false;
        let chat_default = if chat_active {
            (window_w * 0.29).clamp(240., 340.)
        } else {
            0.
        };
        let side_visible = side_panel_open || drawer.is_some();
        let (chat_width, width, w) = panel_widths(
            window_w,
            side_default,
            chat_default,
            side_visible,
            chat_active,
            self.config.company_ui.chat_width.map(|value| value as f32),
            self.config.company_ui.side_width.map(|value| value as f32),
        );
        let h = (size.height.as_f32() - BAR).max(1.);
        if self.viewport != (w, h) {
            self.viewport = (w, h);
            self.scene.resize(w, h);
            self.pressed = None;
        }
        if self.scene.tick(Instant::now()) {
            window.request_animation_frame();
        }
        let spots: Vec<_> = self
            .scene
            .spots()
            .into_iter()
            .filter(|p| {
                let r = p.side * 0.5;
                p.x + r >= 0. && p.x - r <= w && p.y + r + 50. >= 0. && p.y - r <= h
            })
            .collect();
        self.prepare(&spots, window.scale_factor(), cx);
        let bubbles = self.bubble_elements(&spots, cx);
        let mut stage = self
            .stage(cx)
            .children(spots.iter().map(|&spot| self.draw_employee(spot, cx)))
            .children(bubbles);
        if self.pilot.is_none()
            && let Some(index) = self.scene.hover()
            && let Some(spot) = spots.iter().find(|s| s.index == index)
        {
            stage = stage.child(self.profile(*spot, &spots, cx));
        }
        let mut content = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(stage);
        let issue = self.error.is_some()
            || !self.cache.errors.is_empty()
            || self.employees.iter().any(|p| p.model_error.is_some());
        if self.employees.is_empty() {
            let notice = self.error.as_deref().unwrap_or(if self.loading.is_some() {
                "正在读取员工总览…"
            } else {
                "暂无在任员工，可在组织管理中登记试用员工。"
            });
            content = content.child(
                v_flex()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        div()
                            .max_w(px(540.))
                            .text_center()
                            .text_sm()
                            .child(notice.to_owned()),
                    )
                    .when(issue, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("请检查公司总览目录的读写权限。"),
                        )
                    }),
            );
        } else {
            content = content.child(self.zoom_controls(cx));
        }
        if !side_panel_open && self.pilot.as_ref().and_then(|p| p.store.as_ref()).is_some() {
            content = content.child(self.panel_buttons(cx));
        }
        #[cfg(feature = "agent")]
        if let Some(composer) = self.chat_composer(cx) {
            let composer_width = 520_f32.min((w - 16.).max(180.));
            content = content.child(
                div()
                    .absolute()
                    .left(px(((w - composer_width) * 0.5).max(8.)))
                    .bottom(px(18.))
                    .w(px(composer_width))
                    .child(composer),
            );
        }
        if issue && (self.pilot.is_none() || self.error.is_some()) {
            let hover = cx.theme().muted;
            content = content.child(
                div()
                    .id("reload-roster")
                    .absolute()
                    .bottom(px(18.))
                    .left(px(20.))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_sm()
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(if self.loading.is_some() {
                        "读取中…"
                    } else {
                        "重新读取"
                    })
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.load(cx)
                    })),
            );
        }
        #[cfg(feature = "agent")]
        let chat_panel = chat_active.then(|| self.left_column(window, cx));
        #[cfg(not(feature = "agent"))]
        let chat_panel: Option<gpui_kit::AnyElement> = None;
        let settings_overlay = self.settings_open.then(|| self.settings_view(cx));
        let root = v_flex()
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .when(self.resize_drag.is_some(), |root| {
                root.cursor(gpui_kit::CursorStyle::ResizeColumn)
            })
            .on_mouse_move(
                cx.listener(|view, event: &gpui_kit::MouseMoveEvent, _, cx| {
                    let Some(drag) = view.resize_drag else {
                        return;
                    };
                    if event.pressed_button != Some(MouseButton::Left) {
                        view.finish_panel_resize(cx);
                        return;
                    }
                    let delta = event.position.x.as_f32() - drag.start_x;
                    let raw = match drag.target {
                        ResizeTarget::Chat => drag.start_width + delta,
                        ResizeTarget::Side => drag.start_width - delta,
                    };
                    let max = (view.last_window_width - RAIL - MIN_CANVAS_WIDTH).clamp(320., 1600.);
                    let width = raw.clamp(180., max).round() as u32;
                    match drag.target {
                        ResizeTarget::Chat => view.config.company_ui.chat_width = Some(width),
                        ResizeTarget::Side => view.config.company_ui.side_width = Some(width),
                    }
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| {
                    if view.resize_drag.is_some() {
                        view.finish_panel_resize(cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| {
                    if view.resize_drag.is_some() {
                        view.finish_panel_resize(cx);
                    }
                }),
            )
            .track_focus(&self.focus)
            .on_action(cx.listener(|view, _: &ToggleVoiceInput, window, cx| {
                #[cfg(feature = "agent")]
                view.toggle_voice_input(window, cx);
                #[cfg(not(feature = "agent"))]
                let _ = (view, window, cx);
            }))
            .on_key_down(
                cx.listener(|view, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        #[cfg(feature = "agent")]
                        if view.cancel_voice_recording(cx) {
                            cx.stop_propagation();
                            return;
                        }
                        #[cfg(feature = "agent")]
                        if view.close_context_panel(cx) {
                            cx.stop_propagation();
                            return;
                        }
                        if view.settings_open {
                            view.close_settings(cx);
                            cx.stop_propagation();
                            return;
                        }
                        if view.pilot.is_some() {
                            view.focus.focus(window, cx);
                        }
                        if view.panel.is_some()
                            || view.document_panel.is_some()
                            || view.asset_panel.is_some()
                            || view.skill_market_panel.is_some()
                            || view.plugin_panel.is_some()
                        {
                            view.close_side_panels(None, window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        view.reset(cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(self.navigation(cx))
                    .when_some(chat_panel, |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(chat_width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pl(px(10.))
                                .child(panel),
                        )
                        .child(self.resize_handle(
                            "employee-chat-resize",
                            ResizeTarget::Chat,
                            chat_width,
                            cx,
                        ))
                    })
                    .child(content)
                    .when(side_visible, |row| {
                        row.child(self.resize_handle(
                            "employee-side-resize",
                            ResizeTarget::Side,
                            width,
                            cx,
                        ))
                    })
                    .when_some(self.panel.as_ref(), |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(panel.clone()),
                        )
                    })
                    .when_some(self.document_panel.as_ref(), |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(panel.clone()),
                        )
                    })
                    .when_some(self.asset_panel.as_ref(), |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(panel.clone()),
                        )
                    })
                    .when_some(self.skill_market_panel.as_ref(), |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(panel.clone()),
                        )
                    })
                    .when_some(self.plugin_panel.as_ref(), |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(panel.clone()),
                        )
                    })
                    .when_some(drawer, |row, drawer| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(drawer),
                        )
                    }),
            );
        if let Some(overlay) = settings_overlay {
            root.child(overlay).into_any_element()
        } else {
            root.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_widths_respect_preferences_and_keep_canvas_space() {
        let (chat, side, canvas) = panel_widths(1400., 0., 0., false, false, None, None);
        assert_eq!((chat, side), (0., 0.));
        assert!(canvas > 1200.);

        let (chat, side, canvas) =
            panel_widths(1400., 420., 340., true, true, Some(520.), Some(460.));
        assert_eq!(chat, 520.);
        assert_eq!(side, 460.);
        assert!(canvas >= MIN_CANVAS_WIDTH - 1.);

        let (chat, side, canvas) =
            panel_widths(1400., 420., 340., true, true, Some(9000.), Some(9000.));
        assert!(chat >= MIN_CHAT_WIDTH.min(canvas));
        assert!(side >= MIN_SIDE_WIDTH.min(canvas));
        assert!(canvas >= 200.);
    }

    #[test]
    fn narrow_window_shrinks_naturally_without_overflow() {
        let (chat, side, canvas) =
            panel_widths(820., 280., 240., true, true, Some(700.), Some(700.));
        assert!(chat + side + canvas <= 820. - RAIL - 2. * RESIZE_HANDLE_WIDTH + 1.);
        assert!(side > 0. && chat > 0. && canvas > 0.);
    }
}
