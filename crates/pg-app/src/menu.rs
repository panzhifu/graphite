//! Native application menu registration.

use crate::actions::{
    CopySelection, CreateAudio, CreateEllipse, CreateRect, CreateStoryboard, CreateVideo,
    CutSelection, DeleteSelection, FitView, NewProject, OpenProject, PasteClipboard, SaveDocument,
    SelectAll, ToggleBottomDock, ToggleGrid, ToggleLeftDock, ToggleRightDock, ZoomIn, ZoomOut,
};
use gpui_kit::{App, Menu, MenuItem};

/// Register the native menu bar. Actions are handled by the focused view's
/// `on_action` listeners (GPUI dispatches them through the focus chain).
pub fn register(cx: &mut App) {
    let ui = crate::i18n::ui();
    cx.set_menus([
        Menu::new(ui.file).items([
            MenuItem::action(ui.new_project, NewProject),
            MenuItem::action(ui.open_recent_project, OpenProject),
            MenuItem::separator(),
            MenuItem::action(ui.save, SaveDocument),
        ]),
        Menu::new(ui.edit).items([
            MenuItem::action(ui.copy, CopySelection),
            MenuItem::action(ui.cut, CutSelection),
            MenuItem::action(ui.paste, PasteClipboard),
            MenuItem::separator(),
            MenuItem::action(ui.select_all, SelectAll),
            MenuItem::action(ui.delete, DeleteSelection),
        ]),
        Menu::new(ui.view).items([
            MenuItem::action(ui.toggle_left, ToggleLeftDock),
            MenuItem::action(ui.toggle_right, ToggleRightDock),
            MenuItem::action(ui.toggle_bottom, ToggleBottomDock),
            MenuItem::separator(),
            MenuItem::action(ui.toggle_grid, ToggleGrid),
            MenuItem::separator(),
            MenuItem::action(ui.zoom_in, ZoomIn),
            MenuItem::action(ui.zoom_out, ZoomOut),
            MenuItem::action(ui.fit, FitView),
        ]),
        Menu::new(ui.create).items([
            MenuItem::action(ui.storyboard, CreateStoryboard),
            MenuItem::action(ui.rectangle, CreateRect),
            MenuItem::action(ui.ellipse, CreateEllipse),
            MenuItem::separator(),
            MenuItem::action(ui.create_video, CreateVideo),
            MenuItem::action(ui.create_audio, CreateAudio),
        ]),
    ]);
}
