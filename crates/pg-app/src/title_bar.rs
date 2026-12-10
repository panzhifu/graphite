use crate::app_state::AppState;
use crate::input::TITLE_ROW_HEIGHT;
use crate::tab_bar::render_tab_bar;
use gpui_kit::component::Icon;
use gpui_kit::component::{ActiveTheme, IconName, Sizable};
use gpui_kit::*;

struct BarColors {
    background: Hsla,
    foreground: Hsla,
    hover: Hsla,
    active: Hsla,
    close_hover: Hsla,
    close_active: Hsla,
    close_foreground: Hsla,
}

fn colors(cx: &App) -> BarColors {
    let theme = cx.theme();
    BarColors {
        background: theme.background,
        foreground: theme.foreground,
        hover: theme.secondary_hover,
        active: theme.secondary_active,
        close_hover: theme.danger,
        close_active: theme.danger_active,
        close_foreground: theme.danger_foreground,
    }
}

fn caption_button(
    id: &'static str,
    icon: IconName,
    area: WindowControlArea,
    palette: &BarColors,
    close: bool,
) -> AnyElement {
    let hover = if close {
        palette.close_hover
    } else {
        palette.hover
    };
    let active = if close {
        palette.close_active
    } else {
        palette.active
    };
    let foreground = palette.foreground;
    let hover_foreground = if close {
        palette.close_foreground
    } else {
        palette.foreground
    };

    div()
        .id(id)
        .w(px(46.0))
        .h(px(32.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .text_color(foreground)
        .hover(move |style| style.bg(hover).text_color(hover_foreground))
        .active(move |style| style.bg(active).text_color(hover_foreground))
        .window_control_area(area)
        .child(Icon::new(icon).small())
        .into_any_element()
}

pub(crate) fn render_title_bar(
    state: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let palette = colors(cx);

    let caption_buttons = div()
        .id("caption-buttons")
        .absolute()
        .right(px(0.0))
        .top(px(0.0))
        .h_full()
        .flex()
        .items_center()
        .child(caption_button(
            "window-minimize",
            IconName::WindowMinimize,
            WindowControlArea::Min,
            &palette,
            false,
        ))
        .child(caption_button(
            if window.is_maximized() {
                "window-restore"
            } else {
                "window-maximize"
            },
            if window.is_maximized() {
                IconName::WindowRestore
            } else {
                IconName::WindowMaximize
            },
            WindowControlArea::Max,
            &palette,
            false,
        ))
        .child(caption_button(
            "window-close",
            IconName::WindowClose,
            WindowControlArea::Close,
            &palette,
            true,
        ));

    div()
        .id("title-bar")
        .relative()
        .w_full()
        .h(px(TITLE_ROW_HEIGHT))
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .bg(palette.background)
        .child(
            div()
                .h_full()
                .flex_1()
                .min_w_0()
                .window_control_area(WindowControlArea::Drag),
        )
        .child(
            div()
                .h_full()
                .w(px(420.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(WindowControlArea::Drag)
                .child(render_tab_bar(state, cx)),
        )
        .child(
            div()
                .h_full()
                .flex_1()
                .min_w_0()
                .window_control_area(WindowControlArea::Drag),
        )
        .child(caption_buttons)
        .into_any_element()
}
