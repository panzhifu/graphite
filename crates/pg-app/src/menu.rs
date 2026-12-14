//! Native application menu registration.

use crate::actions::{
    CopySelection, CreateEllipse, CreateRect, CreateStoryboard, CutSelection, DeleteSelection,
    FitView, NewProject, OpenProject, PasteClipboard, SaveDocument, SelectAll, ToggleBottomDock,
    ToggleGrid, ToggleLeftDock, ToggleRightDock, ZoomIn, ZoomOut,
};
use gpui_kit::{App, Menu, MenuItem};

/// Register the native menu bar. Actions are handled by the focused view's
/// `on_action` listeners (GPUI dispatches them through the focus chain).
pub fn register(cx: &mut App) {
    cx.set_menus([
        Menu::new("File").items([
            MenuItem::action("New Project", NewProject),
            MenuItem::action("Open Recent Project", OpenProject),
            MenuItem::separator(),
            MenuItem::action("Save", SaveDocument),
        ]),
        Menu::new("Edit").items([
            MenuItem::action("Copy", CopySelection),
            MenuItem::action("Cut", CutSelection),
            MenuItem::action("Paste", PasteClipboard),
            MenuItem::separator(),
            MenuItem::action("Select All", SelectAll),
            MenuItem::action("Delete", DeleteSelection),
        ]),
        Menu::new("View").items([
            MenuItem::action("Toggle Left Panel", ToggleLeftDock),
            MenuItem::action("Toggle Right Panel", ToggleRightDock),
            MenuItem::action("Toggle Bottom Panel", ToggleBottomDock),
            MenuItem::separator(),
            MenuItem::action("Toggle Grid", ToggleGrid),
            MenuItem::separator(),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::action("Fit to Content", FitView),
        ]),
        Menu::new("Create").items([
            MenuItem::action("分镜卡", CreateStoryboard),
            MenuItem::action("Rectangle", CreateRect),
            MenuItem::action("Ellipse", CreateEllipse),
        ]),
    ]);
}
