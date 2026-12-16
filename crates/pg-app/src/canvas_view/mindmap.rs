use std::sync::Arc;

use super::{AppState, CanvasPanel, measure_text};
use gpui_kit::{Context, KeyDownEvent, Modifiers, Window};
use pg_model::{
    Document, KindId, NodeId, Size2D,
    mindmap::{self, Direction},
};

enum Action {
    Child,
    Sibling,
    Edit,
    Move(Direction),
    LayoutRight,
}

impl Action {
    fn from_event(event: &KeyDownEvent, editing: bool) -> Option<Self> {
        if editing || event.prefer_character_input {
            return None;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let held = event.is_held;
        if modifiers.modified() {
            return (!held
                && modifiers == (Modifiers::alt() | Modifiers::shift())
                && key.eq_ignore_ascii_case("f"))
            .then_some(Self::LayoutRight);
        }
        Some(match key {
            "tab" if !held => Self::Child,
            "\\" if !held => Self::Sibling,
            "enter" if !held => Self::Edit,
            "left" => Self::Move(Direction::Left),
            "right" => Self::Move(Direction::Right),
            "up" => Self::Move(Direction::Up),
            "down" => Self::Move(Direction::Down),
            _ => return None,
        })
    }

    fn apply(
        &self,
        state: &mut AppState,
        layout: impl FnOnce(&AppState) -> Arc<Document>,
    ) -> Option<NodeId> {
        if state.selection.len() != 1 || state.resize.is_some() || state.wiring.slicing() {
            return None;
        }
        let current = state.selection.anchor()?;
        if state
            .document
            .nodes()
            .get(current)?
            .flags
            .contains(pg_model::NodeFlags::HIDDEN)
        {
            return None;
        }
        let kind = KindId::from_u128(crate::node_registry::RECT);
        let target = match self {
            Self::Child => state.create_child_node(current, kind)?,
            Self::Sibling => state.create_sibling_node(current, kind)?,
            Self::Edit => current,
            Self::Move(direction) => mindmap::navigate(&state.document, current, *direction)?,
            Self::LayoutRight => {
                if state.tool.is_dragging()
                    || state.wiring.active()
                    || state.slider.is_some()
                    || state.create_start.is_some()
                    || state.panning
                    || !state.preview_transforms.is_empty()
                {
                    return None;
                }
                let commands =
                    mindmap::layout_right(&state.document, current, layout(state).spatial())?;
                if !commands.is_empty() {
                    state.submit_payloads(commands);
                }
                return Some(current);
            }
        };
        state.selection.select(target);
        if let Some(bounds) = state.document.spatial().bounds_of(target) {
            let viewport = Size2D::from_f64(state.viewport.0 as f64, state.viewport.1 as f64);
            let visible = state.camera.visible_world_rect(viewport);
            if !visible.contains(bounds.rect.min()) || !visible.contains(bounds.rect.max()) {
                state.camera.center = bounds.rect.center();
            }
        }
        Some(target)
    }
}

impl CanvasPanel {
    pub(super) fn handle_mindmap_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(action) = Action::from_event(event, self.editor.is_editing()) else {
            return false;
        };
        if !self.focus_handle.is_focused(window)
            || self.context_menu.is_some()
            || self.palette.is_some()
            || self.editor.menu.is_some()
        {
            return false;
        }
        let mut layout = |state: &AppState| {
            self.layout
                .get(state, |text, size| measure_text(window, text, size))
                .0
        };
        let target = self.state.update(cx, |state, scx| {
            let target = action.apply(state, &mut layout)?;
            scx.notify();
            Some(target)
        });
        if target.is_none() {
            return false;
        }
        if matches!(action, Action::Move(_) | Action::LayoutRight) {
            return true;
        }
        let layout = layout(self.state.read(cx));
        self.editor.begin_edit_label(&layout, window, cx) || !matches!(action, Action::Edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::tests::test_state;
    use crate::canvas_view::canvas_layout;
    use gpui_kit::Keystroke;
    use pg_model::{EdgeId, Fixed, NodeFlags, Point2D, ResolvedCommand, Transform2D};

    fn key_event(key: &str, modifiers: Modifiers, is_held: bool) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                key: key.into(),
                modifiers,
                key_char: None,
            },
            is_held,
            prefer_character_input: false,
        }
    }

    fn measured(state: &AppState) -> Arc<Document> {
        Arc::new(canvas_layout(state, |text, _| {
            (text.chars().count() as f64 * 10., 20.)
        }))
    }

    #[test]
    fn grow_and_navigate_a_branch_from_the_keyboard() {
        let mut state = test_state();
        let root = state.create_kind_at(
            KindId::from_u128(crate::node_registry::RECT),
            Point2D::ORIGIN,
        );
        state.selection.select(root);
        let mut key = |key: &str| {
            let event = key_event(key, Modifiers::none(), false);
            Action::from_event(&event, false)?.apply(&mut state, measured)
        };
        assert_eq!(key("\\"), None);
        assert_eq!(key("left"), None);
        assert_eq!(key("enter"), Some(root));
        let first = key("tab").unwrap();
        let second = key("\\").unwrap();
        assert_ne!(first, second);
        assert_eq!(key("up"), Some(first));
        assert_eq!(key("down"), Some(second));
        assert_eq!(key("left"), Some(root));
        assert_eq!(key("right"), Some(first));
    }

    #[test]
    fn only_pan_for_offscreen_targets_and_require_a_single_selection() {
        let mut state = test_state();
        let root = state.create_kind_at(
            KindId::from_u128(crate::node_registry::RECT),
            Point2D::ORIGIN,
        );
        state.selection.select(root);
        state.viewport = (1280., 720.);
        let center = state.camera.center;
        let child = Action::Child.apply(&mut state, measured).unwrap();
        assert_eq!(state.camera.center, center);
        state.camera.center = Point2D::from_f64(4000., 9000.);
        assert_eq!(
            Action::Move(Direction::Left).apply(&mut state, measured),
            Some(root)
        );
        assert_eq!(
            state.camera.center,
            state
                .document
                .spatial()
                .bounds_of(root)
                .unwrap()
                .rect
                .center()
        );
        state.selection.add(child);
        assert_eq!(Action::Child.apply(&mut state, measured), None);
    }

    #[test]
    fn repeat_only_moves_between_existing_topics() {
        for key in ["tab", "\\", "enter"] {
            assert!(Action::from_event(&key_event(key, Modifiers::none(), true), false).is_none());
        }
        assert!(Action::from_event(&key_event("right", Modifiers::none(), true), false).is_some());
    }

    #[test]
    fn layout_shortcut_respects_editing_character_input_and_exact_modifiers() {
        let chord = Modifiers::alt() | Modifiers::shift();
        let mut event = key_event("f", chord, false);
        assert!(matches!(
            Action::from_event(&event, false),
            Some(Action::LayoutRight)
        ));
        assert!(Action::from_event(&event, true).is_none());
        event.prefer_character_input = true;
        assert!(Action::from_event(&event, false).is_none());
        assert!(Action::from_event(&key_event("f", chord, true), false).is_none());
        for modifiers in [
            Modifiers::none(),
            Modifiers::alt(),
            Modifiers::shift(),
            chord | Modifiers::control(),
            chord | Modifiers::command(),
            chord | Modifiers::function(),
        ] {
            assert!(Action::from_event(&key_event("f", modifiers, false), false).is_none());
        }
        for key in ["tab", "enter", "left"] {
            assert!(Action::from_event(&key_event(key, chord, false), false).is_none());
        }
    }

    #[test]
    fn layout_shortcut_uses_measured_sizes_and_one_history_entry_from_a_leaf() {
        let mut state = test_state();
        let kind = KindId::from_u128(crate::node_registry::RECT);
        let root = state.create_kind_at(kind, Point2D::from_f64(100., 50.));
        let upper = state.create_child_node(root, kind).unwrap();
        let lower = state.create_child_node(root, kind).unwrap();
        let leaf = state.create_child_node(upper, kind).unwrap();
        state.set_node_text(upper, "a much wider topic than the stored rectangle");
        state.set_node_text(leaf, "1\n2\n3\n4\n5\n6\n7\n8");
        let other = state.create_kind_at(kind, Point2D::from_f64(1500., 0.));
        let outside = state.create_child_node(other, kind).unwrap();
        state.submit_payload(ResolvedCommand::AddEdge {
            id: EdgeId::new(),
            kind,
            source: leaf,
            target: outside,
        });
        state.selection.select(leaf);
        let event = key_event("F", Modifiers::alt() | Modifiers::shift(), false);
        let shortcut =
            |state: &mut AppState| Action::from_event(&event, false)?.apply(state, measured);
        let transforms = |s: &AppState| {
            [root, upper, lower, leaf, other, outside]
                .map(|id| s.document.nodes().get(id).unwrap().transform)
        };
        let before = transforms(&state);
        let edges = state.document.edges().clone();
        let history = state.document.undo_manager().len();
        let center = state.camera.center;
        state.dirty = false;
        assert_eq!(shortcut(&mut state), Some(leaf));
        assert!(state.dirty);
        assert_eq!(state.camera.center, center);
        assert_eq!(state.selection.anchor(), Some(leaf));
        assert_eq!(state.document.undo_manager().len(), history + 1);
        let after = transforms(&state);
        assert_eq!(before[0], after[0]);
        assert_eq!(before[4..], after[4..]);
        for i in 1..=3 {
            assert_ne!(after[i].position, before[i].position);
            assert_eq!(
                after[i],
                Transform2D {
                    position: after[i].position,
                    ..before[i]
                }
            );
        }
        let layout = measured(&state);
        let rect = |id| layout.spatial().bounds_of(id).unwrap().rect;
        assert!(rect(upper).size.width > before[1].size.width);
        assert!(rect(leaf).size.height > before[3].size.height);
        assert_eq!(
            rect(leaf).min().x,
            rect(upper).max().x + Fixed::from_f64(60.)
        );
        assert_eq!(
            rect(lower).min().y,
            rect(leaf).max().y + Fixed::from_f64(24.)
        );
        assert_eq!(state.document.edges(), &edges);
        state.dirty = false;
        assert_eq!(shortcut(&mut state), Some(leaf));
        assert!(!state.dirty);
        assert_eq!(state.document.undo_manager().len(), history + 1);
        assert!(state.undo());
        assert_eq!(transforms(&state), before);
        assert!(state.redo());
        assert_eq!(transforms(&state), after);
        assert_eq!(state.document.edges(), &edges);
    }

    #[test]
    fn layout_skips_multiple_selection_previews_and_locked_siblings_without_edits() {
        let mut state = test_state();
        let kind = KindId::from_u128(crate::node_registry::RECT);
        let root = state.create_kind_at(kind, Point2D::ORIGIN);
        let sibling = state.create_child_node(root, kind).unwrap();
        let current = state.create_child_node(root, kind).unwrap();
        state.selection.add(root);
        assert_eq!(Action::LayoutRight.apply(&mut state, measured), None);
        state.selection.select(current);
        state
            .preview_transforms
            .insert(sibling, Transform2D::at(50., 0., 20., 60.));
        assert_eq!(Action::LayoutRight.apply(&mut state, measured), None);
        state.cancel_drag();
        state.submit_payload(ResolvedCommand::SetNodeFlag {
            id: sibling,
            flag: NodeFlags::LOCKED.bits(),
            enabled: true,
        });
        let before = state.document.clone();
        state.dirty = false;
        assert_eq!(Action::LayoutRight.apply(&mut state, measured), None);
        assert_eq!(state.document, before);
        assert_eq!(state.selection.anchor(), Some(current));
        assert!(!state.dirty);
    }
}
