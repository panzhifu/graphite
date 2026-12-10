use gpui_kit::{App, KeyBinding, actions};

actions!(
    pg,
    [
        AddNode,
        CreateChildNode,
        CreateSiblingNode,
        MoveNodeUp,
        MoveNodeDown,
        MoveNodeLeft,
        MoveNodeRight,
        EditNode,
        ToggleTheme,
        OpenProject,
        SaveProject,
        SaveProjectAs,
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
        KeyBinding::new("up", MoveNodeUp, Some("Canvas")),
        KeyBinding::new("down", MoveNodeDown, Some("Canvas")),
        KeyBinding::new("left", MoveNodeLeft, Some("Canvas")),
        KeyBinding::new("right", MoveNodeRight, Some("Canvas")),
        KeyBinding::new("tab", CreateChildNode, Some("Canvas")),
        KeyBinding::new("alt-n", CreateSiblingNode, Some("Canvas")),
        KeyBinding::new("alt-tab", CreateSiblingNode, Some("Canvas")),
        KeyBinding::new("enter", EditNode, Some("Canvas")),
        KeyBinding::new("ctrl-t", ToggleTheme, Some("Canvas")),
        KeyBinding::new("ctrl-0", ResetCamera, Some("Canvas")),
        KeyBinding::new("ctrl-shift-f", ZoomToFit, Some("Canvas")),
        KeyBinding::new("escape", CancelInteraction, Some("Canvas")),
        KeyBinding::new("ctrl-z", Undo, Some("Canvas")),
        KeyBinding::new("ctrl-shift-z", Redo, Some("Canvas")),
        KeyBinding::new("ctrl-y", Redo, Some("Canvas")),
        KeyBinding::new("ctrl-o", OpenProject, Some("Canvas")),
        KeyBinding::new("ctrl-s", SaveProject, Some("Canvas")),
        KeyBinding::new("ctrl-shift-s", SaveProjectAs, Some("Canvas")),
    ]);
}
