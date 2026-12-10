//! Keyboard actions, keymap, and continuous key state for canvas navigation.

mod keymap;
mod movement;

pub use keymap::{
    AddNode, CancelInteraction, CloseTab, CreateChildNode, CreateSiblingNode, EditNode,
    MoveNodeDown, MoveNodeLeft, MoveNodeRight, MoveNodeUp, NewTab, NextTab, OpenProject,
    PreviousTab, Redo, ResetCamera, RunAgent, SaveProject, SaveProjectAs, ToggleLanguage,
    ToggleTheme, Undo, ZoomToFit, register_default_shortcuts,
};
pub use movement::{MovementKeys, is_movement_key};
