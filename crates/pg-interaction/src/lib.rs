//! Pure-logic interaction layer: selection, tools and action-to-command
//! mapping. No GUI dependency; the host feeds world-space pointer events.

pub mod action;
mod arrange;
pub mod selection;
pub mod tool;

pub use action::{
    ActionError, ActionOutcome, ZOOM_STEP, action_names, commands_for_action, dispatch_action,
    selection_for_action,
};
pub use pg_geometry::Arrangement;
pub use selection::Selection;
pub use tool::{ToolKind, ToolOutcome, ToolState, move_commands, plan_move_shortcut};

mod wire_path;
pub mod wires;

pub mod resize;
pub mod snap;

pub use snap::{GuideAxis, SnapGuide, SnapResult, SnapSettings, snap_move, threshold_world};
