use super::*;
use gpui_kit::{
    Context, IntoElement, Render, Window,
    component::{ActiveTheme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use std::time::Instant;

impl EmployeeView {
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

impl Render for EmployeeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.project_canvas.is_some() {
            return self.projects_root(window, cx);
        }
        let size = window.viewport_size();
        let window_w = size.width.as_f32();
        let narrow = window_w < 1100.;
        let side_panel_open =
            self.panel.is_some() || self.task_panel.is_some() || self.document_panel.is_some();
        let drawer = if side_panel_open {
            None
        } else {
            self.pilot.as_ref().and_then(pilot::Pilot::drawer)
        };
        let width = if side_panel_open {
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
        let chat_width = if chat_active {
            (window_w * 0.29).clamp(240., 340.)
        } else {
            0.
        };
        let w = (window_w - RAIL - width - chat_width).max(1.);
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
        let mut stage = self
            .stage(cx)
            .children(spots.iter().map(|&spot| self.draw_employee(spot, cx)));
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
        let chat_panel = chat_active.then(|| self.chat_panel(cx)).flatten();
        #[cfg(not(feature = "agent"))]
        let chat_panel: Option<gpui_kit::AnyElement> = None;
        let settings_overlay = self.settings_open.then(|| self.settings_view(cx));
        let root = v_flex()
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .on_key_down(
                cx.listener(|view, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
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
                            || view.task_panel.is_some()
                            || view.document_panel.is_some()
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
                    })
                    .child(content)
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
                    .when_some(self.task_panel.as_ref(), |row, panel| {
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
