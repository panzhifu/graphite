//! Pure-logic shortcut system: parse key combos and chords into string action
//! IDs. No GUI, no document model: the host maps an `ActionId` to whatever
//! command it wants to run.

pub mod key;
pub mod keymap;
pub mod resolver;

pub use key::{Chord, KeyCode, KeyCombo, KeyParseError, Modifiers};
pub use keymap::{
    ActionId, BindConflict, Binding, ContextId, Keymap, ShortcutError, actions, contexts,
};
pub use resolver::{ResolveResult, Resolver};
