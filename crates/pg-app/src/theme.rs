use gpui_kit::component::{ActiveTheme, Theme as KitTheme, ThemeMode};
use gpui_kit::*;
use pg_config::Theme;
use pg_i18n::Language;
use pg_render::CanvasPalette;

pub(crate) fn kit_mode(theme: Theme) -> ThemeMode {
    match theme {
        Theme::Light => ThemeMode::Light,
        Theme::Dark => ThemeMode::Dark,
    }
}

pub(crate) fn apply(theme: Theme, window: Option<&mut Window>, cx: &mut App) {
    KitTheme::change(kit_mode(theme), window, cx);
}

pub(crate) fn apply_locale(language: Language) {
    let locale = match language {
        Language::ZhCn => "zh-CN",
        Language::EnUs => "en",
    };
    gpui_kit::component::set_locale(locale);
}

pub(crate) fn canvas_palette(cx: &App) -> CanvasPalette {
    let theme = cx.theme();
    CanvasPalette {
        background: theme.background,
        dot: theme.muted_foreground.alpha(0.30),
        axis: theme.accent.alpha(0.75),
        edge: theme.accent,
        node_border: theme.border,
        node_selected: theme.accent,
        node_fill: theme.background,
        text: theme.foreground,
    }
}
