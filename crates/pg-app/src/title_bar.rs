use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::*;
use pg_config::Theme;

struct BarColors {
    background: Hsla,
    border: Hsla,
    foreground: Hsla,
    hover: Hsla,
    active: Hsla,
    theme_background: Hsla,
    theme_foreground: Hsla,
}

fn colors(theme: Theme) -> BarColors {
    match theme {
        Theme::Light => BarColors {
            background: hsla(0.0, 0.0, 1.0, 0.96),
            border: hsla(0.0, 0.0, 0.0, 0.08),
            foreground: hsla(0.0, 0.0, 0.12, 1.0),
            hover: hsla(0.0, 0.0, 0.0, 0.06),
            active: hsla(0.0, 0.0, 0.0, 0.10),
            theme_background: hsla(10.0, 0.9, 0.68, 1.0),
            theme_foreground: hsla(8.0, 0.75, 0.42, 1.0),
        },
        Theme::Dark => BarColors {
            background: hsla(220.0, 0.14, 0.14, 0.96),
            border: hsla(0.0, 0.0, 1.0, 0.08),
            foreground: hsla(0.0, 0.0, 0.88, 1.0),
            hover: hsla(0.0, 0.0, 1.0, 0.08),
            active: hsla(0.0, 0.0, 1.0, 0.14),
            theme_background: hsla(220.0, 0.35, 0.32, 1.0),
            theme_foreground: hsla(220.0, 0.30, 0.86, 1.0),
        },
    }
}

fn control_button(
    id: &'static str,
    icon: IconName,
    area: WindowControlArea,
    palette: &BarColors,
) -> AnyElement {
    div()
        .id(id)
        .w(px(34.0))
        .h(px(30.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .text_color(palette.foreground)
        .hover(move |style| style.bg(palette.hover))
        .active(move |style| style.bg(palette.active))
        .window_control_area(area)
        .child(Icon::new(icon).small())
        .into_any_element()
}

pub(crate) fn render_title_bar(
    theme: Theme,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let palette = colors(theme);
    let theme_icon = match theme {
        Theme::Light => IconName::Sun,
        Theme::Dark => IconName::Moon,
    };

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
        .border_color(palette.border)
        .bg(palette.background)
        .text_color(palette.foreground)
        .child(
            div()
                .id("theme-toggle")
                .w(px(28.0))
                .h(px(22.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(palette.theme_background)
                .text_color(palette.theme_foreground)
                .hover(move |style| style.bg(palette.theme_background))
                .active(move |style| style.bg(palette.theme_background))
                .on_click(on_toggle)
                .child(Icon::new(theme_icon).small()),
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
                .text_color(palette.foreground)
                .hover(move |style| style.bg(palette.hover))
                .active(move |style| style.bg(palette.active))
                .child(Icon::new(IconName::Check).small()),
        )
        .child(div().w(px(1.0)).h(px(18.0)).bg(palette.border))
        .child(control_button(
            "window-minimize",
            IconName::WindowMinimize,
            WindowControlArea::Min,
            &palette,
        ))
        .child(control_button(
            "window-maximize",
            IconName::WindowMaximize,
            WindowControlArea::Max,
            &palette,
        ))
        .child(control_button(
            "window-close",
            IconName::WindowClose,
            WindowControlArea::Close,
            &palette,
        ))
        .into_any_element()
}
