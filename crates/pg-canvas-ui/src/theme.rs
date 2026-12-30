//! Theme coordination: register Graphite's preset palettes in gpui-kit's
//! `ThemeRegistry`, select the user's palette + light/dark mode, and keep the
//! component palette readable (the stock `tab_foreground` is nearly invisible).

use gpui_kit::{
    App, WindowAppearance,
    base::{
        ScrollbarMode as BaseScrollbarMode, ScrollbarStyles, ScrollbarTheme, Theme as BaseTheme,
    },
    component::{Theme, ThemeMode, ThemeRegistry, scroll::ScrollbarMode},
    hsla, px, transparent_black,
};

/// Built-in preset palettes. "Default" is gpui-kit's embedded theme; the rest
/// are bundled as JSON and registered at startup. Each variant has a
/// `{variant} Light` and `{variant} Dark` `ThemeConfig`.
pub const PRESET_THEMES: &[&str] = &["Default", "Ocean", "Forest", "Rose", "Slate"];

const PRESET_JSON: &[&str] = &[
    include_str!("../assets/themes/ocean.json"),
    include_str!("../assets/themes/forest.json"),
    include_str!("../assets/themes/rose.json"),
    include_str!("../assets/themes/slate.json"),
];

/// Register all bundled presets into gpui-kit's theme registry. Call once,
/// right after `gpui_kit::init(cx)`.
pub fn register_presets(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    for json in PRESET_JSON {
        if let Err(error) = registry.load_themes_from_str(json) {
            log::warn!(target: "pg_canvas_ui", "failed to load a preset theme: {error}");
        }
    }
}

/// Apply a named palette for the given mode, then re-tune contrast.
///
/// `Theme::change` reloads the mode's registered config and discards our
/// contrast overrides, so `tune_contrast` must run after it. Unknown variants
/// fall back to gpui-kit's default light/dark config.
pub fn apply_theme(variant: &str, mode: ThemeMode, cx: &mut App) {
    let (light, dark) = {
        let registry = ThemeRegistry::global(cx);
        let light_name = format!("{variant} Light");
        let dark_name = format!("{variant} Dark");
        let light = registry
            .themes()
            .get(light_name.as_str())
            .cloned()
            .unwrap_or_else(|| registry.default_light_theme().clone());
        let dark = registry
            .themes()
            .get(dark_name.as_str())
            .cloned()
            .unwrap_or_else(|| registry.default_dark_theme().clone());
        (light, dark)
    };
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    Theme::change(mode, None, cx);
    // Graphite uses one scrollbar behavior everywhere: reveal on scroll/drag,
    // fade out when idle. Override platform hover/always defaults before
    // applying the shared slim thumb style.
    Theme::set_scrollbar_mode(ScrollbarMode::Scrolling, cx);
    tune_contrast(cx);
}

/// Slim, pill-shaped scrollbars for Base-owned scroll containers (multiline
/// inputs, editors) matching Graphite's floating scrollbars.
fn tune_scrollbar_style(cx: &mut App) {
    let (muted, primary) = {
        let theme = Theme::global(cx);
        (theme.muted_foreground, theme.primary)
    };
    let motion = BaseTheme::global(cx).scrollbar.motion();
    let styles = ScrollbarStyles::default()
        .track(|track| track.bg(transparent_black()).width(px(10.)))
        .track_hover(|track| track.bg(transparent_black()).width(px(10.)))
        .track_active(|track| track.bg(transparent_black()).width(px(10.)))
        .thumb(|thumb| {
            thumb
                .bg(muted.alpha(0.28))
                .width(px(4.))
                .inset(px(3.))
                .radius(px(999.))
                .min_length(px(36.))
        })
        .thumb_hover(|thumb| {
            thumb
                .bg(muted.alpha(0.48))
                .width(px(6.))
                .inset(px(2.))
                .radius(px(999.))
                .min_length(px(36.))
        })
        .thumb_active(|thumb| {
            thumb
                .bg(primary.alpha(0.62))
                .width(px(6.))
                .inset(px(2.))
                .radius(px(999.))
                .min_length(px(36.))
        });
    BaseTheme::global_mut(cx).scrollbar = ScrollbarTheme::new()
        .with_mode(BaseScrollbarMode::Scrolling)
        .with_motion(motion)
        .with_styles(styles);
}

/// Resolve the configured mode string ("light" / "dark" / otherwise system).
pub fn mode_from_config(theme: &str, appearance: WindowAppearance) -> ThemeMode {
    match theme {
        "light" => ThemeMode::Light,
        "dark" => ThemeMode::Dark,
        _ => ThemeMode::from(appearance),
    }
}

/// Raise the contrast of the muted text tokens that gpui-component ships too
/// faint, so dock tab titles ("canvas", "inspector", "console") and secondary
/// labels stay legible in both light and dark modes.
pub fn tune_contrast(cx: &mut App) {
    let dark = Theme::global(cx).mode.is_dark();
    let (muted, tab) = if dark {
        (hsla(0.0, 0.0, 0.78, 1.0), hsla(0.0, 0.0, 0.85, 1.0))
    } else {
        (hsla(0.0, 0.0, 0.42, 1.0), hsla(0.0, 0.0, 0.30, 1.0))
    };
    Theme::update(cx, |theme| {
        theme.colors.muted_foreground = muted;
        theme.colors.tab_foreground = tab;
    });
    tune_scrollbar_style(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::theme::ThemeSet;

    #[test]
    fn preset_theme_files_are_valid_theme_sets() {
        for json in PRESET_JSON {
            let set: ThemeSet =
                serde_json::from_str(json).unwrap_or_else(|e| panic!("invalid preset theme: {e}"));
            let light = set.themes.iter().any(|t| !t.mode.is_dark());
            let dark = set.themes.iter().any(|t| t.mode.is_dark());
            assert!(
                light && dark,
                "preset '{}' must have light + dark",
                set.name
            );
        }
    }
}
