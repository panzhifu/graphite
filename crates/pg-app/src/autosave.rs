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
    if enabled {
        tick(
            state,
            store,
            interval.max(Duration::from_secs(1)),
            Instant::now(),
            window,
            cx,
        );
    }
}

fn tick(
    state: Entity<AppState>,
    store: pg_storage::AutosaveStore,
    interval: Duration,
    since: Instant,
    window: &mut Window,
    cx: &mut App,
) {
    let since = if since.elapsed() >= interval {
        let current = state.read(cx);
        if current.dirty
            && let Err(error) = current.autosave_active(&store)
        {
            log::warn!(target: "graphite", "autosave failed: {error}");
        }
        Instant::now()
    } else {
        since
    };
    window.on_next_frame(move |window, cx| tick(state, store, interval, since, window, cx));
}
