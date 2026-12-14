//! UI-thread autosave service.
//!
//! `SqliteProjectStore` owns an `Rc<Connection>` and is not thread-safe, so
//! autosave runs on the GPUI UI thread via `on_next_frame`, following the pan
//! loop pattern in `canvas_view.rs`.

use std::time::{Duration, Instant};

use crate::app_state::AppState;
use gpui_kit::{App, Entity, Window};

/// Start a frame-driven timer that periodically writes a crash-recovery
/// snapshot of the dirty active canvas.
pub fn start_autosave(
    window: &mut Window,
    cx: &mut App,
    state: Entity<AppState>,
    store: pg_storage::AutosaveStore,
    interval: Duration,
    enabled: bool,
) {
    tick(state, store, interval, enabled, Instant::now(), window, cx);
}

fn tick(
    state: Entity<AppState>,
    store: pg_storage::AutosaveStore,
    interval: Duration,
    enabled: bool,
    since: Instant,
    window: &mut Window,
    cx: &mut App,
) {
    if enabled && since.elapsed() >= interval {
        let dirty = state.read(cx).dirty;
        if dirty && let Err(error) = state.read(cx).autosave_active(&store) {
            log::warn!(target: "graphite", "autosave failed: {error}");
        }
        let since = Instant::now();
        window.on_next_frame(move |window, cx| {
            tick(state, store, interval, enabled, since, window, cx)
        });
    } else {
        window.on_next_frame(move |window, cx| {
            tick(state, store, interval, enabled, since, window, cx)
        });
    }
}
