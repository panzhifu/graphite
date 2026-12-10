use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::*;

fn control_button(id: &'static str, icon: IconName, area: WindowControlArea) -> AnyElement {
    div()
        .id(id)
        .w(px(34.0))
        .h(px(30.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .hover(|style| style.bg(hsla(0.0, 0.0, 0.0, 0.06)))
        .active(|style| style.bg(hsla(0.0, 0.0, 0.0, 0.10)))
        .window_control_area(area)
        .child(Icon::new(icon).small())
        .into_any_element()
}

pub fn render_title_bar() -> AnyElement {
    div()
        .absolute()
        .top(px(20.0))
        .right(px(8.0))
        .h(px(34.0))
        .flex()
        .items_center()
        .gap_1()
        .px(px(6.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(hsla(0.0, 0.0, 0.0, 0.08))
        .bg(hsla(0.0, 0.0, 1.0, 0.96))
        .child(
            div()
                .id("theme-toggle")
                .w(px(28.0))
                .h(px(22.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(hsla(10.0, 0.9, 0.68, 1.0))
                .text_color(hsla(8.0, 0.75, 0.42, 1.0))
                .hover(|style| style.bg(hsla(10.0, 0.95, 0.72, 1.0)))
                .active(|style| style.bg(hsla(10.0, 0.95, 0.62, 1.0)))
                .child(Icon::new(IconName::Sun).small()),
        )
        .child(
            div()
                .id("pin-window")
                .w(px(24.0))
                .h(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .hover(|style| style.bg(hsla(0.0, 0.0, 0.0, 0.06)))
                .active(|style| style.bg(hsla(0.0, 0.0, 0.0, 0.10)))
                .child(Icon::new(IconName::Check).small()),
        )
        .child(
            div()
                .w(px(1.0))
                .h(px(18.0))
                .bg(hsla(0.0, 0.0, 0.0, 0.08)),
        )
        .child(control_button(
            "window-minimize",
            IconName::WindowMinimize,
            WindowControlArea::Min,
        ))
        .child(control_button(
            "window-maximize",
            IconName::WindowMaximize,
            WindowControlArea::Max,
        ))
        .child(control_button(
            "window-close",
            IconName::WindowClose,
            WindowControlArea::Close,
        ))
        .into_any_element()
}
