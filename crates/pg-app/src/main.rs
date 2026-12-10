#![windows_subsystem = "windows"]

mod agent_panel;
mod app_state;
mod app_view;
mod input;
mod tab_bar;
mod theme;
mod title_bar;
mod workspace;

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use pg_config::{AppConfig, default_config_path};
use pg_shortcuts::register_default_shortcuts;

use app_state::AppState;
use theme::apply as apply_theme;

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            register_default_shortcuts(cx);

            let config_path = default_config_path();
            let config = match &config_path {
                Some(path) => match AppConfig::load(path) {
                    Ok(config) => config,
                    Err(error) => {
                        eprintln!("failed to load config {}: {error}", path.display());
                        AppConfig::default()
                    }
                },
                None => AppConfig::default(),
            };

            apply_theme(config.theme, None, cx);

            let options = WindowOptions {
                window_min_size: None,
                ..TitleBar::window_options()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                let view = cx.new(|cx| AppState::new(window, cx, config, config_path));
                let focus_handle = view.read(cx).focus_handle.clone();
                window.focus(&focus_handle, cx);
                view
            })
            .detach();
        });
}
