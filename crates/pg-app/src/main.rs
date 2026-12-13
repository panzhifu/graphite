//! Graphite application entry point.

// On Windows release builds, hide the console window so only the app GUI shows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app_state;
mod canvas_view;
mod menu;
mod panels;
mod shell;
mod workspace;

use actions::*;
use gpui_kit::*;
use pg_config::ConfigStore;

fn main() {
    // Load configuration and install logging before anything else.
    let config_store = pg_config::FileConfigStore::with_default_directory();
    let config = config_store.load().unwrap_or_else(|error| {
        eprintln!("failed to load application config: {error}");
        pg_config::AppConfig::default()
    });
    let log_config = pg_log::LogConfig {
        directory: std::path::PathBuf::from(&config.log.directory),
        file_name: config.log.file_name.clone(),
        max_bytes: config.log.max_bytes,
        max_archives: config.log.max_archives,
        level: pg_log::LevelFilter::parse_level(&config.log.level),
    };
    let _logger = match pg_log::init(&log_config) {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("failed to initialize logger: {error}");
            return;
        }
    };
    log::info!(
        target: "graphite",
        "application started, config at {}",
        pg_log::safe_path(&config_store.path().to_string_lossy())
    );

    gpui_kit::application()
        // AllAssets embeds the complete Lucide catalog: the toolbar uses
        // icons outside the small default set.
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            menu::register(cx);
            cx.bind_keys([
                // Canvas context: editing keys only apply while the canvas has
                // focus, so typing in a panel input never triggers them.
                KeyBinding::new("backspace", DeleteSelection, Some("canvas")),
                KeyBinding::new("delete", DeleteSelection, Some("canvas")),
                KeyBinding::new("cmd-a", SelectAll, Some("canvas")),
                KeyBinding::new("ctrl-a", SelectAll, Some("canvas")),
                KeyBinding::new("cmd-=", ZoomIn, Some("canvas")),
                KeyBinding::new("ctrl-=", ZoomIn, Some("canvas")),
                KeyBinding::new("cmd--", ZoomOut, Some("canvas")),
                KeyBinding::new("ctrl--", ZoomOut, Some("canvas")),
                KeyBinding::new("v", SetToolSelect, Some("canvas")),
                KeyBinding::new("h", SetToolHand, Some("canvas")),
                KeyBinding::new("r", CreateRect, Some("canvas")),
                KeyBinding::new("o", CreateEllipse, Some("canvas")),
                // Workspace context: global chrome shortcuts.
                KeyBinding::new("cmd-z", Undo, None),
                KeyBinding::new("ctrl-z", Undo, None),
                KeyBinding::new("cmd-shift-z", Redo, None),
                KeyBinding::new("ctrl-shift-z", Redo, None),
                KeyBinding::new("cmd-s", SaveDocument, None),
                KeyBinding::new("ctrl-s", SaveDocument, None),
                KeyBinding::new("cmd-b", ToggleLeftDock, None),
                KeyBinding::new("ctrl-b", ToggleLeftDock, None),
                KeyBinding::new("cmd-shift-b", ToggleRightDock, None),
                KeyBinding::new("ctrl-shift-b", ToggleRightDock, None),
                KeyBinding::new("cmd-j", ToggleBottomDock, None),
                KeyBinding::new("ctrl-j", ToggleBottomDock, None),
                KeyBinding::new("cmd-g", ToggleGrid, None),
                KeyBinding::new("ctrl-g", ToggleGrid, None),
            ]);
            let window_size = size(px(1280.0), px(800.0));
            let bounds = Bounds::centered(None, window_size, cx);
            // niri (and most tiling Wayland compositors) do not draw a traditional
            // system titlebar. Use GPUI's client-side TitleBar component instead:
            // its window_options hide the native bar so we draw our own with controls.
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..gpui_kit::component::TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("Graphite");
                let view = cx.new(|cx| workspace::Workspace::new(window, cx));
                let canvas_focus = view.read(cx).canvas_focus_handle(cx);
                canvas_focus.focus(window, cx);
                view
            })
            .detach();
        });

    pg_log::flush();
}
