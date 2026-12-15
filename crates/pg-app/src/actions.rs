//! GPUI-native actions for keyboard-driven editing.

use gpui_kit::Action;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct DeleteSelection;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct CopySelection;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct CutSelection;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct PasteClipboard;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct SelectAll;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ZoomIn;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ZoomOut;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct SaveDocument;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct NewProject;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct OpenProject;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct FitView;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct SetToolSelect;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct SetToolHand;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ToggleLeftDock;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ToggleRightDock;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ToggleBottomDock;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ToggleGrid;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct CreateRect;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct CreateEllipse;

/// Create a node of a registered kind, used by data-driven menus and the
/// right-click quick-create menu.
#[derive(Clone, PartialEq, Eq, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct CreateNode {
    pub kind: u128,
}

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct CreateVideo;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct CreateAudio;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ShowInspector;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct SaveCopy;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct NewCanvas;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct SaveAll;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct SplitPane;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ClosePane;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct FocusNextPane;
