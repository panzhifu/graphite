use gpui_kit::{
    App, Context, ElementId, Entity, FontWeight, Hsla, IntoElement, SharedString, TestSupportExt,
    Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Sizable, h_flex,
        input::{Escape, Input, InputState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

use super::{Drawer, Edit};

#[derive(Clone, Copy)]
pub(super) enum Tone {
    Plain,
    Soft,
    Solid,
    Danger,
}

pub(super) fn heading(label: &'static str) -> impl IntoElement {
    div()
        .whitespace_nowrap()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

pub(super) fn detail(label: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}

pub(super) fn divider(cx: &App) -> impl IntoElement {
    div()
        .w_full()
        .h(px(1.))
        .flex_shrink_0()
        .bg(cx.theme().border)
}

pub(super) fn badge(label: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    status_badge(label, cx.theme().primary, cx)
}

pub(super) fn status_badge(
    label: impl Into<SharedString>,
    color: Hsla,
    cx: &App,
) -> impl IntoElement {
    div()
        .rounded(px(6.))
        .px(px(8.))
        .py(px(2.))
        .text_size(px(12.))
        .line_height(px(18.))
        .whitespace_nowrap()
        .flex_shrink_0()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().foreground)
        .bg(color.alpha(0.14))
        .child(label.into())
}

impl Drawer {
    pub(super) fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        tone: Tone,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let t = cx.theme();
        let hover = match tone {
            Tone::Solid => t.primary.alpha(0.82),
            Tone::Danger => t.danger.alpha(0.13),
            _ => t.primary.alpha(0.12),
        };
        let button = div()
            .id(id)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .h(px(28.))
            .max_w_full()
            .overflow_hidden()
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(12.))
            .whitespace_nowrap()
            .font_weight(FontWeight::MEDIUM)
            .child(div().truncate().child(label.into()));
        let button = match tone {
            Tone::Plain => button.text_color(t.muted_foreground),
            Tone::Soft => button.bg(t.primary.alpha(0.07)).text_color(t.primary),
            Tone::Solid => button.bg(t.primary).text_color(t.primary_foreground),
            Tone::Danger => button.text_color(t.danger),
        };
        button
            .when(self.busy, |b| b.opacity(0.52))
            .when(!self.busy, |b| {
                b.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |drawer, _, window, cx| {
                        if !drawer.busy {
                            drawer.focus.focus(window, cx);
                            action(drawer, window, cx);
                        }
                    }))
            })
            .test_support()
    }

    pub(super) fn input(&self, id: &'static str, state: &Entity<InputState>) -> impl IntoElement {
        div()
            .id(id)
            .min_w_0()
            .w_full()
            .child(Input::new(state).small().disabled(self.busy))
            .test_support()
    }

    pub(super) fn cancel_button(&self, cx: &Context<Self>) -> impl IntoElement {
        self.button("cancel-form", "取消", Tone::Plain, cx, Self::cancel)
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let hover = t.muted;
        let pad = if self.compact { 14. } else { 22. };
        h_flex()
            .flex_shrink_0()
            .w_full()
            .gap_2()
            .px(px(pad))
            .py(px(if self.compact { 12. } else { 17. }))
            .border_b_1()
            .border_color(t.border)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(if self.compact { 18. } else { 21. }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.person.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .child(detail(self.person.display_number.clone(), cx)),
                    )
                    .child(status_badge(
                        self.person.status.clone(),
                        if self.person.status == "试用" {
                            t.warning
                        } else {
                            t.success
                        },
                        cx,
                    )),
            )
            .when(self.data.is_some() && self.edit.is_none(), |row| {
                row.child(self.button("edit-staff", "编辑", Tone::Soft, cx, Self::start_staff))
            })
            .child(
                div()
                    .id("close-drawer")
                    .flex_shrink_0()
                    .size(px(if self.compact { 28. } else { 30. }))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(Icon::new(IconName::X).size(px(16.)))
                    .on_click(cx.listener(|this, _, window, cx| this.dismiss(window, cx)))
                    .test_support(),
            )
    }

    fn body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = v_flex()
            .flex_shrink_0()
            .w_full()
            .p(px(if self.compact { 14. } else { 22. }))
            .gap(px(if self.compact { 14. } else { 18. }));
        if let Some(data) = &self.data {
            if let Some(Edit::Staff(form)) = &self.edit {
                return body.child(self.staff_form(form, &data.organization, cx));
            }
            body = body
                .child(self.details(data, cx))
                .child(divider(cx))
                .child(self.tags(data, cx))
                .child(divider(cx))
                .child(self.memories(data, cx));
            if let Some(model) = self.person.model.as_ref() {
                body = body.child(divider(cx)).child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("形象 · {}", model.title())),
                        )
                        .child(detail(model.intent().to_owned(), cx)),
                );
            }
        } else if !self.busy {
            body = body.child(self.button(
                "retry-drawer",
                "重新读取档案",
                Tone::Soft,
                cx,
                |this, window, cx| {
                    this.search
                        .update(cx, |input, c| input.set_value("", window, c));
                    this.search(false, cx);
                },
            ));
        }
        body
    }

    fn feedback(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (message, error) = if self.busy {
            ("正在同步试用库…".to_owned(), false)
        } else {
            match &self.notice {
                Some(Ok(message)) => (message.clone(), false),
                Some(Err(reason)) => (reason.clone(), true),
                None => (String::new(), false),
            }
        };
        div()
            .flex_shrink_0()
            .text_size(px(12.))
            .line_height(px(18.))
            .when(!message.is_empty(), |d| {
                d.px(px(22.))
                    .py(px(8.))
                    .text_color(if error { t.danger } else { t.primary })
                    .bg(if error {
                        t.danger.alpha(0.08)
                    } else {
                        t.primary.alpha(0.06)
                    })
                    .child(message)
            })
    }
}

impl Render for Drawer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.compact = window.viewport_size().width.as_f32() < 1100.;
        let t = cx.theme();
        v_flex()
            .id("company-drawer")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .rounded(px(16.))
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .bg(t.background)
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(t.foreground)
            .on_action(cx.listener(|view, _: &Escape, window, cx| view.escape(window, cx)))
            .on_key_down(cx.listener(|view, e: &gpui_kit::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    view.escape(window, cx)
                }
            }))
            .child(self.header(cx))
            .child(self.feedback(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("profile-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(self.body(cx)),
                    )
                    .child(floating_scrollbar(&self.scroll, cx)),
            )
            .test_support()
    }
}
