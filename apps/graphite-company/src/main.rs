//! Graphite application entry point.

// On Windows release builds, hide the console window so only the app GUI shows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use graphite_mindmap_model as mindmap;

#[cfg(target_os = "macos")]
#[used]
#[unsafe(link_section = "__TEXT,__info_plist")]
static INFO_PLIST: [u8; include_bytes!("../../../assets/macos/Info.plist").len()] =
    *include_bytes!("../../../assets/macos/Info.plist");
mod actions;
#[cfg(feature = "agent")]
mod ai_settings;
mod app_state;
mod app_state_event_feed;
mod app_state_plugins;
mod app_state_recovery;
mod autosave;
mod canvas_files;
mod canvas_tab;
mod canvas_view;
mod clipboard_ui;
// Ledger API is exercised by module tests; host/UI wiring is a later ticket.
#[allow(dead_code)]
mod company_workbench;
mod context_menu;
#[cfg(feature = "agent")]
mod context_settings;
mod creation;
#[cfg(test)]
mod store_ui_tests;
use pg_canvas_ui::{dock_skin, pan_keys, theme};
mod edges;
mod employee;
mod employee_scene;
mod event_feed;
mod formula;
mod home_canvases;
mod i18n;
mod menu;
mod minimap;
mod node_paint;
mod node_registry;
mod node_ui;
mod pan_loop;
mod panels;
mod project_tabs;
mod resize;
mod seed;
mod shell;
mod ui_error;
mod welcome;
mod workspace;
mod zoom;

use actions::*;
use gpui_kit::*;
use pg_config::ConfigStore;

fn saved_keymap(json: &str) -> Result<pg_shortcuts::Keymap, pg_shortcuts::ShortcutError> {
    use pg_shortcuts::{Keymap, actions};

    let mut map = Keymap::from_json_full(json)?;
    // Settings saves a full snapshot. Older snapshots predate Find, and the
    // settings page only lists actions that have at least one binding.
    let find = actions::action(actions::FIND);
    if map.bindings_for(&find).is_empty() {
        for binding in Keymap::default_keymap().bindings_for(&find) {
            if map.action_for(&binding.chord, &binding.context).is_none()
                && !map.has_longer_prefix(&binding.chord, &binding.context)
            {
                map.bind(binding.chord, binding.action, binding.context)?;
            }
        }
    }
    Ok(map)
}

fn load_keymap(
    store: &pg_config::FileConfigStore,
    config: &pg_config::AppConfig,
) -> pg_shortcuts::Keymap {
    if let Some(json) = config.shortcuts.custom_bindings.as_deref()
        && let Ok(map) = saved_keymap(json)
    {
        return map;
    }
    let config_path = store.path();
    let path = config_path
        .parent()
        .map_or_else(
            || std::path::PathBuf::from("."),
            std::path::Path::to_path_buf,
        )
        .join(&config.shortcuts.keymap_path);
    match std::fs::read_to_string(&path) {
        Ok(text) => match pg_shortcuts::Keymap::from_json(&text) {
            Ok(keymap) => keymap,
            Err(_) => {
                log::warn!(target: "graphite", "invalid shortcuts");
                pg_shortcuts::Keymap::default_keymap()
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            pg_shortcuts::Keymap::default_keymap()
        }
        Err(_) => {
            log::warn!(target: "graphite", "cannot read shortcuts");
            pg_shortcuts::Keymap::default_keymap()
        }
    }
}

fn startup_notice(config: bool, log: bool, db: bool) -> Option<String> {
    let ui = crate::i18n::ui();
    let warnings = [
        config.then_some(ui.config_fallback),
        log.then_some(ui.log_fallback),
        db.then_some(ui.db_fallback),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    (!warnings.is_empty()).then(|| warnings.join(" "))
}

fn load_settings(store: &impl ConfigStore) -> (pg_config::AppConfig, bool) {
    match store.load() {
        Ok(config) => (config, false),
        Err(_) => (pg_config::AppConfig::default(), true),
    }
}

fn start_logging(config: &pg_config::AppConfig) -> bool {
    let log_config = pg_log::LogConfig {
        directory: std::path::PathBuf::from(&config.log.directory),
        file_name: config.log.file_name.clone(),
        max_bytes: config.log.max_bytes,
        max_archives: config.log.max_archives,
        level: pg_log::LevelFilter::parse_level(&config.log.level),
    };
    pg_log::init(&log_config).is_ok_and(|handle| !handle.is_degraded())
}

fn main() {
    pg_shell::inherit_system_proxy();
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    if mode.as_deref() == Some(std::ffi::OsStr::new("--employee-avatar")) {
        if let Err(error) = pg_employee::avatar_cli(args) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("company-mcp")) {
        #[cfg(feature = "agent")]
        std::process::exit(company_workbench::mcp_server::run_cli(args));
        #[cfg(not(feature = "agent"))]
        {
            eprintln!("company-mcp requires the agent feature");
            std::process::exit(1);
        }
    }
    let open_editor = mode.as_deref() == Some(std::ffi::OsStr::new("--editor"));
    let config_store = pg_config::FileConfigStore::with_default_directory();
    let (config, config_failed) = load_settings(&config_store);
    let log_failed = !start_logging(&config);
    let keymap = open_editor.then(|| load_keymap(&config_store, &config));
    launch(config, keymap, config_failed, log_failed);
    pg_log::flush();
}

fn launch(
    config: pg_config::AppConfig,
    keymap: Option<pg_shortcuts::Keymap>,
    config_failed: bool,
    log_failed: bool,
) {
    // Locale comes from the config file (`appearance.locale`); zh* selects
    // Chinese, anything else English. The switcher was removed, so the choice
    // only changes when the user edits the config.
    let language = i18n::Language::parse(&config.appearance.locale);
    let theme_mode = config.appearance.theme.clone();
    let theme_variant = config.appearance.theme_variant.clone();

    gpui_kit::application()
        // AllAssets embeds the complete Lucide catalog: the toolbar uses
        // icons outside the small default set.
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            cx.set_app_identity("com.graphite.company", "Graphite Company");
            #[cfg(feature = "agent")]
            cx.bind_keys([
                KeyBinding::new(
                    "up",
                    employee::HistoryPrevious,
                    Some("EmployeeChat > Input"),
                ),
                KeyBinding::new("down", employee::HistoryNext, Some("EmployeeChat > Input")),
                KeyBinding::new(
                    "ctrl-p",
                    employee::HistoryPreviousDirect,
                    Some("EmployeeChat > Input"),
                ),
                KeyBinding::new(
                    "ctrl-n",
                    employee::HistoryNextDirect,
                    Some("EmployeeChat > Input"),
                ),
                KeyBinding::new(
                    "tab",
                    employee::SlashMenuAccept,
                    Some("EmployeeChat > Input"),
                ),
                KeyBinding::new(
                    "escape",
                    employee::SlashMenuClose,
                    Some("EmployeeChat > Input"),
                ),
                KeyBinding::new("ctrl-shift-space", employee::ToggleVoiceInput, None),
            ]);

            // Register bundled palettes, then apply the configured one + mode.
            theme::register_presets(cx);
            let mode = theme::mode_from_config(&theme_mode, cx.window_appearance());
            theme::apply_theme(&theme_variant, mode, cx);

            let Some(keymap) = keymap else {
                i18n::activate_with_plugins(language, &pg_model::PluginRegistry::new(), cx);
                let mut options = window_options(cx);
                options.window_min_size = Some(size(px(860.), px(540.)));
                gpui_kit::open_window(options, cx, employee::open).detach();
                return;
            };
            let catalog = std::sync::Arc::new(pg_plugin_host::PluginCatalog::new(
                pg_plugin_host::PluginCatalog::default_directory(),
            ));
            let plugins = catalog
                .build_registry(crate::seed::seed_document().1)
                .unwrap_or_else(|_| {
                    log::warn!(target: "graphite", "plugin catalog unavailable at startup");
                    crate::seed::seed_document().1
                });
            i18n::activate_with_plugins(language, &plugins, cx);
            cx.bind_keys([
                // Editing/save/zoom shortcuts are owned by pg-shortcuts and
                // dispatched through AppState::run_action; only the actions
                // with no keymap binding remain here.
                KeyBinding::new("v", SetToolSelect, Some("canvas")),
                KeyBinding::new("h", SetToolHand, Some("canvas")),
                KeyBinding::new("shift-v", CreateVideo, Some("canvas")),
                KeyBinding::new("shift-a", CreateAudio, Some("canvas")),
                KeyBinding::new("f", FitView, Some("canvas")),
                // Workspace context: global chrome shortcuts.
                KeyBinding::new("cmd-b", ToggleLeftDock, None),
                KeyBinding::new("ctrl-b", ToggleLeftDock, None),
                KeyBinding::new("cmd-shift-b", ToggleRightDock, None),
                KeyBinding::new("ctrl-shift-b", ToggleRightDock, None),
                #[cfg(debug_assertions)]
                KeyBinding::new("cmd-j", ToggleBottomDock, None),
                #[cfg(debug_assertions)]
                KeyBinding::new("ctrl-j", ToggleBottomDock, None),
                KeyBinding::new("cmd-alt-g", ToggleGrid, None),
                KeyBinding::new("ctrl-alt-g", ToggleGrid, None),
            ]);
            gpui_kit::open_window(window_options(cx), cx, move |window, cx| {
                window.set_window_title("Graphite");
                let view = cx.new(|cx| {
                    let mut workspace =
                        workspace::Workspace::new(window, cx, keymap.clone(), &config);
                    let db_failed = workspace.state.read(cx).project_store.is_none();
                    workspace.startup_notice = startup_notice(config_failed, log_failed, db_failed);
                    workspace
                });
                let canvas_focus = view.read(cx).canvas_focus_handle(cx);
                canvas_focus.focus(window, cx);
                view
            })
            .detach();
        });
}

fn window_options(cx: &App) -> WindowOptions {
    let window_size = size(px(1280.0), px(800.0));
    let bounds = Bounds::centered(None, window_size, cx);
    // niri (and most tiling Wayland compositors) do not draw a traditional
    // system titlebar. Use GPUI's client-side TitleBar component instead:
    // its window_options hide the native bar so we draw our own with controls.
    // GPUI only consumes WindowOptions::icon on Linux X11; Windows
    // embeds it as an ID=1 ICO resource (see build.rs), and macOS uses
    // the app bundle. Load the 256px PNG produced by build.rs here.
    #[cfg(target_os = "linux")]
    let icon = {
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/graphite-icon-256.png"));
        let rgba = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .expect("embed generated app icon")
            .to_rgba8();
        Some(std::sync::Arc::new(rgba))
    };
    #[cfg(not(target_os = "linux"))]
    let icon = None;

    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        icon,
        // Wayland desktop environments match `.desktop` icons by app id.
        app_id: Some("com.graphite.editor".to_string()),
        ..gpui_kit::component::TitleBar::window_options()
    }
}

#[cfg(test)]
mod tests {
    use pg_shortcuts::{Chord, Keymap, actions, contexts};

    #[test]
    fn saved_shortcuts_gain_find_without_overriding_existing_bindings_or_prefixes() {
        let find = actions::action(actions::FIND);
        let context = contexts::context(contexts::CANVAS);
        let chord = |value: &str| value.parse::<Chord>().unwrap();
        let load = |map: &Keymap| super::saved_keymap(&map.to_json().unwrap()).unwrap();
        let mut map = Keymap::new();
        assert_eq!(
            load(&map).action_for(&chord("Ctrl+F"), &context),
            Some(&find)
        );
        map.bind(
            chord("Ctrl+F"),
            actions::action(actions::SAVE),
            contexts::context(contexts::GLOBAL),
        )
        .unwrap();
        map.bind(
            chord("Super+F, Super+S"),
            actions::action(actions::SAVE_AS),
            context.clone(),
        )
        .unwrap();
        assert_eq!(load(&map), map);
        let mut remapped = Keymap::new();
        remapped.bind(chord("Ctrl+J"), find, context).unwrap();
        assert_eq!(load(&remapped), remapped);
    }
}
