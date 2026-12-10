use gpui_kit::{actions, App, KeyBinding};

actions!(
    pg,
    [
        AddNode,
        ResetCamera,
        ZoomToFit,
        CancelInteraction,
        DeleteSelection,
        Undo,
        Redo,
    ]
);

pub fn register_default_shortcuts(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-n", AddNode, Some("Canvas")),
        KeyBinding::new("ctrl-0", ResetCamera, Some("Canvas")),
        KeyBinding::new("ctrl-shift-f", ZoomToFit, Some("Canvas")),
        KeyBinding::new("escape", CancelInteraction, Some("Canvas")),
    ]);
}
