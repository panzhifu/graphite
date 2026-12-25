//! Frame-driven WASD camera panning helpers for the canvas panel.

use crate::app_state::AppState;
use gpui_kit::{App, Context, Entity, Keystroke, WeakEntity, Window};
use std::time::Instant;

/// Longest stretch of panning credited to a single frame, so a stalled frame
/// never turns into one large jump.
const MAX_FRAME_SECONDS: f64 = 0.05;

/// Feed a key press or release into the pan-key state. Returns true if a new
/// pan loop should be started.
pub(crate) fn set_pan_key(
    state: &Entity<AppState>,
    keystroke: &Keystroke,
    pressed: bool,
    cx: &mut Context<crate::canvas_view::CanvasPanel>,
) -> bool {
    // Modified keys keep their normal meaning; only bare W/A/S/D pan.
    if keystroke.modifiers.modified() {
        return false;
    }
    let is_pan_key = state.update(cx, |state, _| state.pan_keys.set(&keystroke.key, pressed));
    pressed && is_pan_key
}

/// Mark the pan loop active and schedule its first frame.
pub(crate) fn start_pan_loop(
    state: &Entity<AppState>,
    panel: WeakEntity<crate::canvas_view::CanvasPanel>,
    window: &mut Window,
    cx: &mut Context<crate::canvas_view::CanvasPanel>,
) {
    let already_running = state.update(cx, |state, _| {
        let already_running = state.pan_loop_active;
        state.pan_loop_active = true;
        already_running
    });
    if already_running {
        return;
    }
    let state = state.clone();
    window.on_next_frame(move |window, cx| pan_frame(state, panel, Instant::now(), window, cx));
}

/// Pan by one frame's worth, then keep looping while a pan key is held.
fn pan_frame(
    state: Entity<AppState>,
    panel: WeakEntity<crate::canvas_view::CanvasPanel>,
    since: Instant,
    window: &mut Window,
    cx: &mut App,
) {
    let now = Instant::now();
    let seconds = now
        .duration_since(since)
        .as_secs_f64()
        .min(MAX_FRAME_SECONDS);
    let held = state.update(cx, |state, _| {
        let delta = state.pan_keys.delta(seconds);
        state.camera.pan_by_screen_delta(delta);
        !state.pan_keys.is_idle()
    });
    let still_panning = held && panel.update(cx, |_, cx| cx.notify()).is_ok();
    if !still_panning {
        state.update(cx, |state, _| state.pan_loop_active = false);
        return;
    }
    window.on_next_frame(move |window, cx| pan_frame(state, panel, now, window, cx));
}
