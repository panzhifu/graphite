//! Graphite application entry point.

// On Windows release builds, hide the console window so only the app GUI shows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod canvas_view;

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

    gpui_kit::application().run(|cx: &mut App| {
        gpui_kit::init(cx);
        cx.bind_keys([
            KeyBinding::new("backspace", DeleteSelection, Some("canvas")),
            KeyBinding::new("delete", DeleteSelection, Some("canvas")),
            KeyBinding::new("cmd-a", SelectAll, Some("canvas")),
            KeyBinding::new("ctrl-a", SelectAll, Some("canvas")),
            KeyBinding::new("cmd-z", Undo, Some("canvas")),
            KeyBinding::new("ctrl-z", Undo, Some("canvas")),
            KeyBinding::new("cmd-shift-z", Redo, Some("canvas")),
            KeyBinding::new("ctrl-shift-z", Redo, Some("canvas")),
            KeyBinding::new("cmd-=", ZoomIn, Some("canvas")),
            KeyBinding::new("ctrl-=", ZoomIn, Some("canvas")),
            KeyBinding::new("cmd--", ZoomOut, Some("canvas")),
            KeyBinding::new("ctrl--", ZoomOut, Some("canvas")),
            KeyBinding::new("cmd-s", SaveDocument, Some("canvas")),
            KeyBinding::new("ctrl-s", SaveDocument, Some("canvas")),
        ]);
        let window_size = size(px(1280.0), px(800.0));
        let bounds = Bounds::centered(None, window_size, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // None means the OS draws the title bar; a Some(titlebar) is a
            // signal to GPUI that the app draws its own and hides the system one.
            titlebar: None,
            // Explicitly request server-side (OS) decorations on X11/Wayland.
            window_decorations: Some(WindowDecorations::Server),
            focus: true,
            show: true,
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("Graphite");
            let view = cx.new(canvas_view::CanvasView::new);
            window.focus(&view.read(cx).focus_handle(), cx);
            view
        })
        .detach();
    });

    pg_log::flush();
}
