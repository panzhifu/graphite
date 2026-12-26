//! Native application menu registration.

#[cfg(debug_assertions)]
use crate::actions::ToggleBottomDock;
use crate::actions::{
    CopySelection, CreateNode, CutSelection, DeleteSelection, FindNodes, FitView, NewProject,
    OpenProject, PasteClipboard, SaveDocument, SelectAll, ToggleGrid, ToggleLeftDock,
    ToggleRightDock, ZoomIn, ZoomOut,
};
use gpui_kit::{App, Menu, MenuItem};

/// Register the native menu bar. Actions are handled by the focused view's
/// `on_action` listeners (GPUI dispatches them through the focus chain).
pub fn register_with_plugins(cx: &mut App, plugins: &pg_model::PluginRegistry) {
    let ui = crate::i18n::ui();
    let mut create = vec![];
    for entry in crate::node_registry::NodeKindRegistry::creatable_with(plugins) {
        create.push(MenuItem::action(
            entry.name().into_owned(),
            CreateNode {
                kind: entry.id(),
                at: None,
            },
        ));
    }
    cx.set_menus([
        Menu::new(ui.file).items([
            MenuItem::action(ui.new_project, NewProject),
            MenuItem::action(ui.open_recent_project, OpenProject),
            MenuItem::separator(),
            MenuItem::action(ui.new_canvas, crate::actions::NewCanvas),
            MenuItem::action(format!("{} .graphite…", ui.open), crate::actions::OpenFile),
            MenuItem::action(ui.save, SaveDocument),
            MenuItem::action(
                format!("{} .graphite…", ui.shortcut_action_save_as),
                crate::actions::SaveFileAs,
            ),
            MenuItem::action(ui.save_copy, crate::actions::SaveCopy),
            MenuItem::action(ui.save_all, crate::actions::SaveAll),
        ]),
        Menu::new(ui.edit).items([
            MenuItem::action(ui.copy, CopySelection),
            MenuItem::action(ui.cut, CutSelection),
            MenuItem::action(ui.paste, PasteClipboard),
            MenuItem::separator(),
            MenuItem::action(ui.select_all, SelectAll),
            MenuItem::action(ui.delete, DeleteSelection),
            MenuItem::separator(),
            MenuItem::action(ui.shortcut_action_find, FindNodes),
        ]),
        Menu::new(ui.view).items([
            MenuItem::action(ui.toggle_left, ToggleLeftDock),
            MenuItem::action(ui.toggle_right, ToggleRightDock),
            #[cfg(debug_assertions)]
            MenuItem::action(ui.toggle_bottom, ToggleBottomDock),
            MenuItem::separator(),
            MenuItem::action(ui.toggle_grid, ToggleGrid),
            MenuItem::separator(),
            MenuItem::action(ui.zoom_in, ZoomIn),
            MenuItem::action(ui.zoom_out, ZoomOut),
            MenuItem::action(ui.fit, FitView),
        ]),
        Menu::new(ui.create).items(create),
    ]);
}
