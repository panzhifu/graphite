#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_panel;
mod app_state;
mod app_state_impl;
mod app_state_input;
mod app_state_interaction;
mod app_state_project;
mod app_view;
mod file_dock;
mod input;
mod runtime_state;
mod settings_view;
mod tab_bar;
mod theme;
mod title_bar;
mod workspace;

use std::{path::PathBuf, sync::Arc};

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use pg_config::{ConfigStore, default_config_path, default_log_dir};
use pg_log::LogConfig;
use pg_shortcuts::register_default_shortcuts;

use app_state::AppState;
use theme::{apply as apply_theme, apply_locale};

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            register_default_shortcuts(cx);

            let config_path =
                default_config_path().unwrap_or_else(|| PathBuf::from("settings.json"));
            let config_store = Arc::new(ConfigStore::load(config_path.clone()));
            let config = config_store.get();

            let log_dir = default_log_dir().unwrap_or_else(|| PathBuf::from("logs"));
            let log_config = LogConfig {
                directory: log_dir,
                ..LogConfig::default()
            };
            if let Err(error) = pg_log::init(log_config) {
                eprintln!("failed to initialize logger: {error}");
            }
            if let Some(failure) = config_store.start_failure() {
                log::warn!("settings: not read at start; using defaults; {failure}");
            }
            log::info!(
                target: "pg_app",
                "started; config={}; settings_unread={}",
                pg_log::safe_path(&config_path),
                config_store.unread()
            );

            apply_theme(config.theme, None, cx);
            apply_locale(config.language);

            let window_size = size(
                px(config.window.width.max(640) as f32),
                px(config.window.height.max(480) as f32),
            );
            let bounds = Bounds::centered(None, window_size, cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: None,
                ..TitleBar::window_options()
            };

            let shutdown_store = config_store.clone();
            cx.on_app_quit(move |_| {
                let store = shutdown_store.clone();
                async move {
                    if let Err(error) = store.flush() {
                        log::warn!("failed to flush settings on exit: {error}");
                    }
                    pg_log::flush();
                }
            })
            .detach();

            gpui_kit::open_window(options, cx, move |window, cx| {
                let store = config_store;
                let view = cx.new(|cx| AppState::new(window, cx, config, store));
                view.update(cx, |app, cx| app.attach_dock_center(window, cx));
                let focus_handle = view.read(cx).focus_handle.clone();
                window.focus(&focus_handle, cx);
                view
            })
            .detach();
        });

    pg_log::flush();
}
