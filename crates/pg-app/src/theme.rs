//! Theme coordination: follow the OS light/dark appearance and keep the
//! component palette readable (the stock `tab_foreground` is nearly invisible).

use gpui_kit::{
    App, WindowAppearance,
    component::{Theme, ThemeMode},
    hsla,
};

/// Apply an OS appearance to the component theme, then re-tune contrast.
/// Safe to call repeatedly (startup and on every appearance change).
///
/// `Theme::change` reloads the mode's registered palette, which would discard
/// our contrast overrides, so `tune_contrast` must run after it.
pub(super) fn apply_system_appearance(appearance: WindowAppearance, cx: &mut App) {
    let mode = ThemeMode::from(appearance);
    if Theme::global(cx).mode != mode {
        Theme::change(mode, None, cx);
    }
    tune_contrast(cx);
}

/// Raise the contrast of the muted text tokens that gpui-component ships too
/// faint, so dock tab titles ("canvas", "inspector", "console") and secondary
/// labels stay legible in both light and dark modes.
pub(super) fn tune_contrast(cx: &mut App) {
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
}
