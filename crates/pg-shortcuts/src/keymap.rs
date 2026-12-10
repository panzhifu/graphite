use std::rc::Rc;

use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate, actions};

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
        ToggleLanguage,
        NewTab,
        CloseTab,
        NextTab,
        PreviousTab,
        OpenProject,
        SaveProject,
        SaveProjectAs,
        ResetCamera,
        ZoomToFit,
        CancelInteraction,
        DeleteSelection,
        RunAgent,
        ToggleSettings,
        Undo,
        Redo,
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutGroup {
    App,
    Canvas,
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortcutDef {
    pub id: &'static str,
    pub group: ShortcutGroup,
    pub key: &'static str,
    pub context: &'static str,
    pub description_zh: &'static str,
    pub description_en: &'static str,
}

pub const DEFAULT_SHORTCUTS: &[ShortcutDef] = &[
    ShortcutDef {
        id: "app.new_tab",
        group: ShortcutGroup::App,
        key: "ctrl-t",
        context: "App",
        description_zh: "新建标签页",
        description_en: "New tab",
    },
    ShortcutDef {
        id: "app.close_tab",
        group: ShortcutGroup::App,
        key: "ctrl-w",
        context: "App",
        description_zh: "关闭标签页",
        description_en: "Close tab",
    },
    ShortcutDef {
        id: "app.next_tab",
        group: ShortcutGroup::App,
        key: "ctrl-tab",
        context: "App",
        description_zh: "下一个标签页",
        description_en: "Next tab",
    },
    ShortcutDef {
        id: "app.previous_tab",
        group: ShortcutGroup::App,
        key: "ctrl-shift-tab",
        context: "App",
        description_zh: "上一个标签页",
        description_en: "Previous tab",
    },
    ShortcutDef {
        id: "app.toggle_theme",
        group: ShortcutGroup::App,
        key: "alt-t",
        context: "App",
        description_zh: "切换主题",
        description_en: "Toggle theme",
    },
    ShortcutDef {
        id: "app.toggle_language",
        group: ShortcutGroup::App,
        key: "ctrl-l",
        context: "App",
        description_zh: "切换语言",
        description_en: "Toggle language",
    },
    ShortcutDef {
        id: "app.open_project",
        group: ShortcutGroup::App,
        key: "ctrl-o",
        context: "App",
        description_zh: "打开工程",
        description_en: "Open project",
    },
    ShortcutDef {
        id: "app.save_project",
        group: ShortcutGroup::App,
        key: "ctrl-s",
        context: "App",
        description_zh: "保存工程",
        description_en: "Save project",
    },
    ShortcutDef {
        id: "app.save_project_as",
        group: ShortcutGroup::App,
        key: "ctrl-shift-s",
        context: "App",
        description_zh: "另存为",
        description_en: "Save project as",
    },
    ShortcutDef {
        id: "canvas.add_node",
        group: ShortcutGroup::Canvas,
        key: "ctrl-n",
        context: "Canvas && !Input",
        description_zh: "添加节点",
        description_en: "Add node",
    },
    ShortcutDef {
        id: "canvas.create_child",
        group: ShortcutGroup::Canvas,
        key: "tab",
        context: "Canvas && !Input",
        description_zh: "创建子节点",
        description_en: "Create child node",
    },
    ShortcutDef {
        id: "canvas.create_sibling",
        group: ShortcutGroup::Canvas,
        key: "alt-n",
        context: "Canvas && !Input",
        description_zh: "创建同级节点",
        description_en: "Create sibling node",
    },
    ShortcutDef {
        id: "canvas.edit_node",
        group: ShortcutGroup::Canvas,
        key: "enter",
        context: "Canvas && !Input",
        description_zh: "编辑节点",
        description_en: "Edit node",
    },
    ShortcutDef {
        id: "canvas.delete_selection",
        group: ShortcutGroup::Canvas,
        key: "delete",
        context: "Canvas && !Input",
        description_zh: "删除选中节点",
        description_en: "Delete selected node",
    },
    ShortcutDef {
        id: "canvas.delete_selection_backspace",
        group: ShortcutGroup::Canvas,
        key: "backspace",
        context: "Canvas && !Input",
        description_zh: "删除选中节点",
        description_en: "Delete selected node",
    },
    ShortcutDef {
        id: "canvas.move_node_up",
        group: ShortcutGroup::Canvas,
        key: "up",
        context: "Canvas && !Input",
        description_zh: "向上移动节点",
        description_en: "Move node up",
    },
    ShortcutDef {
        id: "canvas.move_node_down",
        group: ShortcutGroup::Canvas,
        key: "down",
        context: "Canvas && !Input",
        description_zh: "向下移动节点",
        description_en: "Move node down",
    },
    ShortcutDef {
        id: "canvas.move_node_left",
        group: ShortcutGroup::Canvas,
        key: "left",
        context: "Canvas && !Input",
        description_zh: "向左移动节点",
        description_en: "Move node left",
    },
    ShortcutDef {
        id: "canvas.move_node_right",
        group: ShortcutGroup::Canvas,
        key: "right",
        context: "Canvas && !Input",
        description_zh: "向右移动节点",
        description_en: "Move node right",
    },
    ShortcutDef {
        id: "canvas.cancel_interaction",
        group: ShortcutGroup::Canvas,
        key: "escape",
        context: "Canvas",
        description_zh: "取消交互",
        description_en: "Cancel interaction",
    },
    ShortcutDef {
        id: "canvas.reset_camera",
        group: ShortcutGroup::Canvas,
        key: "ctrl-0",
        context: "Canvas && !Input",
        description_zh: "重置相机",
        description_en: "Reset camera",
    },
    ShortcutDef {
        id: "canvas.zoom_to_fit",
        group: ShortcutGroup::Canvas,
        key: "ctrl-shift-f",
        context: "Canvas && !Input",
        description_zh: "缩放到内容",
        description_en: "Zoom to fit",
    },
    ShortcutDef {
        id: "canvas.undo",
        group: ShortcutGroup::Canvas,
        key: "ctrl-z",
        context: "Canvas && !Input",
        description_zh: "撤销",
        description_en: "Undo",
    },
    ShortcutDef {
        id: "canvas.redo",
        group: ShortcutGroup::Canvas,
        key: "ctrl-shift-z",
        context: "Canvas && !Input",
        description_zh: "重做",
        description_en: "Redo",
    },
    ShortcutDef {
        id: "canvas.redo_alt",
        group: ShortcutGroup::Canvas,
        key: "ctrl-y",
        context: "Canvas && !Input",
        description_zh: "重做",
        description_en: "Redo",
    },
    ShortcutDef {
        id: "agent.run",
        group: ShortcutGroup::Agent,
        key: "ctrl-enter",
        context: "AgentPanel",
        description_zh: "运行 Agent",
        description_en: "Run agent",
    },
    ShortcutDef {
        id: "app.settings",
        group: ShortcutGroup::App,
        key: "ctrl-comma",
        context: "App",
        description_zh: "打开设置",
        description_en: "Open settings",
    },
];

pub fn default_shortcuts() -> &'static [ShortcutDef] {
    DEFAULT_SHORTCUTS
}

fn action_for(id: &str) -> Box<dyn Action> {
    match id {
        "app.new_tab" => Box::new(NewTab),
        "app.close_tab" => Box::new(CloseTab),
        "app.next_tab" => Box::new(NextTab),
        "app.previous_tab" => Box::new(PreviousTab),
        "app.toggle_theme" => Box::new(ToggleTheme),
        "app.toggle_language" => Box::new(ToggleLanguage),
        "app.open_project" => Box::new(OpenProject),
        "app.save_project" => Box::new(SaveProject),
        "app.save_project_as" => Box::new(SaveProjectAs),
        "canvas.add_node" => Box::new(AddNode),
        "canvas.create_child" => Box::new(CreateChildNode),
        "canvas.create_sibling" => Box::new(CreateSiblingNode),
        "canvas.edit_node" => Box::new(EditNode),
        "canvas.delete_selection" | "canvas.delete_selection_backspace" => {
            Box::new(DeleteSelection)
        }
        "canvas.move_node_up" => Box::new(MoveNodeUp),
        "canvas.move_node_down" => Box::new(MoveNodeDown),
        "canvas.move_node_left" => Box::new(MoveNodeLeft),
        "canvas.move_node_right" => Box::new(MoveNodeRight),
        "canvas.cancel_interaction" => Box::new(CancelInteraction),
        "canvas.reset_camera" => Box::new(ResetCamera),
        "canvas.zoom_to_fit" => Box::new(ZoomToFit),
        "canvas.undo" => Box::new(Undo),
        "canvas.redo" | "canvas.redo_alt" => Box::new(Redo),
        "agent.run" => Box::new(RunAgent),
        "app.settings" => Box::new(ToggleSettings),
        _ => panic!("unknown shortcut id: {id}"),
    }
}

pub fn register_default_shortcuts(cx: &mut App) {
    let bindings = default_shortcuts()
        .iter()
        .map(|shortcut| {
            let predicate = match KeyBindingContextPredicate::parse(shortcut.context) {
                Ok(predicate) => predicate,
                Err(error) => panic!("invalid shortcut context for {}: {error}", shortcut.id),
            };
            match KeyBinding::load(
                shortcut.key,
                action_for(shortcut.id),
                Some(Rc::new(predicate)),
                false,
                None,
                cx,
            ) {
                Ok(binding) => binding,
                Err(error) => panic!("invalid shortcut key for {}: {error}", shortcut.id),
            }
        })
        .collect::<Vec<_>>();

    cx.bind_keys(bindings);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn default_shortcut_ids_are_unique() {
        let mut ids = HashSet::new();

        for shortcut in default_shortcuts() {
            assert!(
                ids.insert(shortcut.id),
                "duplicate shortcut id: {}",
                shortcut.id
            );
        }
    }

    #[test]
    fn default_shortcuts_have_no_duplicate_key_in_same_context() {
        let mut keys = HashSet::new();

        for shortcut in default_shortcuts() {
            let signature = (shortcut.context, shortcut.key);
            assert!(
                keys.insert(signature),
                "duplicate key {:?} in context {:?}",
                shortcut.key,
                shortcut.context
            );
        }
    }

    #[test]
    fn every_default_shortcut_has_known_action() {
        for shortcut in default_shortcuts() {
            let _ = action_for(shortcut.id);
        }
    }
}
