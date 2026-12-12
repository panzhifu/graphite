//! GPUI-native actions for keyboard-driven editing.

use gpui_kit::Action;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct DeleteSelection;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct SelectAll;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct Undo;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct Redo;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ZoomIn;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct ZoomOut;

#[derive(Clone, PartialEq, Default, Debug, Action)]
#[action(namespace = graphite, no_json)]
pub struct SaveDocument;
