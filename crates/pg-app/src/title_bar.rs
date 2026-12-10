use crate::app_state::AppState;
use crate::input::TITLE_ROW_HEIGHT;
use crate::tab_bar::render_tab_bar;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable};
use gpui_kit::*;
use pg_config::Theme;
use pg_i18n::{Language, TextKey, text};

struct BarColors {
    background: Hsla,
    border: Hsla,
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
        border: theme.border,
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

fn client_button(
    id: &'static str,
    icon: Option<IconName>,
    label: Option<&'static str>,
    tooltip: &'static str,
    palette: &BarColors,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let mut button = Button::new(id).tooltip(tooltip).small();
    if let Some(icon) = icon {
        button = button.icon(icon);
    }
    if let Some(label) = label {
        button = button.label(label);
    }

    button
        .text_color(palette.foreground)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click)
        .into_any_element()
}

pub(crate) fn render_title_bar(
    state: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let palette = colors(cx);
    let theme_icon = match state.config.theme {
        Theme::Light => IconName::Sun,
        Theme::Dark => IconName::Moon,
    };
    let language_label: &'static str = match state.config.language {
        Language::ZhCn => "EN",
        Language::EnUs => "中",
    };

    div()
        .id("title-bar")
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
                .window_control_area(WindowControlArea::Drag)
                .child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(8.0))
                        .min_w_0()
                        .child(client_button(
                            "theme-toggle",
                            Some(theme_icon),
                            None,
                            text(state.config.language, TextKey::ThemeToggle),
                            &palette,
                            cx.listener(AppState::toggle_theme_click),
                        ))
                        .child(client_button(
                            "language-toggle",
                            None,
                            Some(language_label),
                            text(state.config.language, TextKey::LanguageToggle),
                            &palette,
                            cx.listener(AppState::toggle_language_click),
                        ))
                        .child(div().w(px(1.0)).h(px(18.0)).bg(palette.border))
                        .child(render_tab_bar(state, cx)),
                ),
        )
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
        ))
        .into_any_element()
}
