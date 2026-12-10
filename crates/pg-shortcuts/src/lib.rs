//! Keyboard actions, keymap, and continuous key state for canvas navigation.

mod keymap;
mod movement;

pub use keymap::{
    AddNode, CancelInteraction, CreateChildNode, CreateSiblingNode, EditNode, MoveNodeDown,
    MoveNodeLeft, MoveNodeRight, MoveNodeUp, OpenProject, Redo, ResetCamera, SaveProject,
    SaveProjectAs, ToggleTheme, Undo, ZoomToFit, register_default_shortcuts,
};
pub use movement::{MovementKeys, is_movement_key};
