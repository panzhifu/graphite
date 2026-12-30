//! Message key registry. The `messages!` invocation below is the single
//! source of truth for which UI texts exist: it generates the `Messages`
//! struct (one `&'static str` field per key) and the `KEYS` list used to
//! validate every language file in the test module of `mod.rs`.

macro_rules! keys {
    ($($key:ident;)* @agent { $($ai:ident;)* } $($rest:ident;)*) => {
        // In release builds the console panel and its menu item are compiled
        // out, leaving a couple of labels unused. That is intentional.
        #[cfg_attr(not(debug_assertions), allow(dead_code))]
        pub(crate) struct Messages {
            $(pub $key: &'static str,)*
            $(#[cfg(feature = "agent")] pub $ai: &'static str,)*
            $(pub $rest: &'static str,)*
        }

        /// Every key each language file must contain, in declaration order.
        /// Test-only: the test module of `mod.rs` validates the language
        /// files against this list.
        #[cfg(test)]
        pub(crate) const KEYS: &[&str] = &[$(stringify!($key),)* $(stringify!($ai),)* $(stringify!($rest),)*];

        /// Build a `Messages` from a parsed language file. Panics on startup
        /// with the missing key name if the file is out of date: this is the
        /// runtime last line of defense; the keystore test enforces it at
        /// compile/test time so a broken file cannot ship unnoticed.
        pub(crate) fn from_table(table: &std::collections::BTreeMap<String, String>, lang: &str) -> Messages {
            let get = |key: &str| -> &'static str {
                table
                    .get(key)
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| panic!("i18n [{lang}] missing or empty key `{key}`"))
                    .to_owned()
                    .leak()
            };
            Messages {
                $($key: get(stringify!($key)),)*
                $(#[cfg(feature = "agent")] $ai: get(stringify!($ai)),)*
                $($rest: get(stringify!($rest)),)*
            }
        }
    };
}

keys! {
    // --- Menu bar ---
    file;
    db_fallback;
    config_fallback;
    log_fallback;
    index_pending;
    repair_index;
    index_repaired;
    edit;
    view;
    create;
    new_project;
    open_recent_project;
    save;
    copy;
    cut;
    paste;
    select_all;
    delete;
    duplicate_node;
    inspect_node;
    collapse_branch;
    expand_branch;
    arrange_selection;
    arrange_row;
    arrange_column;
    arrange_grid;
    save_all;
    save_copy;

    // --- Panels & window chrome ---
    toggle_left;
    toggle_right;
    toggle_bottom;
    toggle_grid;
    zoom_in;
    zoom_out;
    fit;
    welcome;
    settings;
    new_canvas;
    new_canvas_short;
    close_canvas_tab;
    outline;
    inspector;
    no_logs;
    empty;
    nothing;

    // --- Node kinds ---
    image;
    video;
    audio;
    node;
    group;
    ungroup;
    resources;
    no_resources;
    create_video;
    create_audio;
    insert_code;
    insert_image;
    insert_video;
    insert_audio;
    category_basic;
    category_media;
    category_story;
    category_plugin;

    // --- Style editor ---
    style;
    fill_color;
    stroke_color;
    text_color;
    stroke_width;
    corner_radius;
    font_size;
    copy_style;
    paste_style;
    reset_style;
    placeholder;
    click_edit;
    label;
    text;
    edit_label;

    // --- Wires ---
    wire;
    curve;
    straight;
    orthogonal;
    wire_tip;
    auto_size;
    manual_size;

    // --- Inspector: node properties & ports ---
    name;
    size;
    hidden;
    locked;
    ports;
    input;
    output;
    port_type;
    left;
    right;
    top;
    bottom;
    many;
    single;
    remove;
    add_input;
    add_output;

    // --- Media / preview ---
    image_missing;
    reference;
    preview;
    paste_image;
    double_click_image;
    palette_prompt;
    palette_no_matches;
    find_prompt;
    find_previous;
    find_next;
    find_close;

    // --- Wire errors (also surfaced as hints) ---
    split_failed;
    self_wire;
    direction_error;
    type_error;
    duplicate;
    occupied;
    unavailable;
    conflict;

    // --- Status bar / counters ---
    node_count;
    node_count_singular;
    selection_count;
    unsaved;
    saved;

    // --- Number field validation ---

    // --- Welcome / home ---
    home;
    welcome_blurb;
    recent;
    recent_projects;
    favorites;
    open_parent_folder;
    no_matching_projects;
    minutes_ago;
    hours_ago;
    days_ago;
    just_now;
    toggle_favorite;
    remove_from_list_only;
    home_project_manage;
    home_project_collapse;
    home_project_reveal;
    home_project_delete;
    home_project_warning;
    home_project_cancel;
    home_project_name_hint;
    home_project_deleted;

    // --- Project / folder browser ---
    project_files;
    open;
    browse;
    canvases;
    home_canvas_search;
    home_canvas_empty;
    canvas_count;
    canvas_root;
    new_folder;
    find_files;
    search_hint;
    import_canvas;
    import_asset;
    exports;
    open_exports;
    collapse_all;
    refresh;
    rename;
    rename_project;
    duplicate_canvas;
    copy_path;
    move_to;
    move_to_ellipsis;
    reveal_in_folder;
    close_project;
    close_other;
    close_right;
    close_all;
    no_matching_canvases;
    no_open_canvases;
    or_double_click_canvas;

    // --- Dialogs ---
    ok;
    create_project;
    project_name;
    parent_folder;
    default_parent_folder;
    remember_parent;
    save_unsaved_changes;
    save_and_continue;
    discard;
    move_to_trash;
    move_to_project_trash;
    trash_recover_hint;
    copy_suffix;
    edit_shortcut;
    shortcut_example;
    about_blurb;
    move_rel_path_hint;

    // --- Settings ---
    show_home;
    restore_tabs;
    show_grid;
    smart_snapping;
    show_minimap;
    reverse_zoom;
    autosave_snapshots;
    zoom_sensitivity;
    snapshot_interval;
    collision_mode;
    theme;
    theme_variant;
    theme_light;
    theme_dark;
    theme_system;
    appearance_group;
    recent_projects_count;
    restore_defaults;
    settings_general;
    settings_view;
    settings_editing;
    settings_language;
    settings_plugins;
    // Shortcut editor: context group names and per-action friendly labels.
    shortcut_context_global;
    shortcut_context_canvas;
    shortcut_context_text_edit;
    shortcut_hint;
    shortcut_action_new_project;
    shortcut_action_open_project;
    shortcut_action_new_canvas;
    shortcut_action_close_tab;
    shortcut_action_save_all;
    shortcut_action_save;
    shortcut_action_save_as;
    shortcut_action_undo;
    shortcut_action_redo;
    shortcut_action_delete;
    shortcut_action_select_all;
    shortcut_action_find;
    shortcut_action_zoom_in;
    shortcut_action_zoom_out;
    shortcut_action_copy;
    shortcut_action_cut;
    shortcut_action_paste;
    shortcut_action_group;
    shortcut_action_ungroup;
    plugin_installed;
    plugin_add;
    plugin_remove;
    plugin_enabled;
    plugin_disabled;
    plugin_version;
    plugin_source;
    plugin_capabilities;
    plugin_capability_none;
    plugin_no_kinds;
    plugin_tools;
    plugin_install_hint;
    plugin_status_failed;
    plugin_none_installed;
    plugin_capability_not_enforced;
    language;

    // --- AI settings ---
    @agent {
        settings_ai;
        ai_provider;
        ai_provider_deepseek;
        ai_provider_openai_compatible;
        ai_provider_ollama;
        ai_model;
        ai_base_url;
        ai_api_key;
        ai_permission;
        ai_reasoning_effort;
        ai_key_hint;
        ai_save_settings;
        ai_save_key;
        ai_delete_key;
        ai_permission_ask;
        ai_permission_trust;
        ai_permission_readonly;
        ai_permission_deny;
        ai_permission_yolo;
    }

    // --- About & updates ---
    settings_about;
    about_app_group;
    about_updates_group;
    about_updates_hint;
    about_version;
    about_platform;
    update_check;
    update_download;
    update_install;
    update_idle;
    update_checking;
    update_up_to_date;
    update_available;
    update_downloading;
    update_ready;
    update_installing;
    update_auto_check;
    update_auto_check_hint;
    update_auto_download;
    update_auto_download_hint;
    update_auto_install;
    update_auto_install_hint;
    update_status;
    update_release_notes;


    // --- Note panel literals ---
    note_panel_title;
    note_title;
    note_priority;
    note_priority_normal;
    note_priority_high;
    note_priority_urgent;
    note_tab_body;
    note_tab_plan;
    note_tab_checklist;
    note_body_placeholder;
    note_done;
    note_clear_body;
    note_section_progress;
    note_progress;
    note_hours;
    note_owner;
    note_item1;
    note_item2;
    note_item3;
    note_item4;
    note_item5;
    note_item6;

    // --- Structured error messages ---
    error_config_parse_failed;
    error_config_read_failed;
    error_config_write_failed;
    error_project_not_found;
    error_project_version_unsupported;
    error_project_corrupted;
    error_storage_io_error;
    error_node_type_not_found;
    error_unknown_node;
    error_unknown_edge;
    error_plugin_load_failed;
    error_permission_denied;
    error_command_rejected;
    error_invalid_argument;
    error_agent_http_error;
    error_agent_stream_error;
    error_invalid_name;
    error_required_input;
    error_invalid_credential;
    error_credential_failed;
    error_invalid_shortcut;
    error_clipboard_empty;
    error_invalid_file;
    error_stale_data;
    error_no_open_canvas;
    error_update_failed;
    error_internal;
}
