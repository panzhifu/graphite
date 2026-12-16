use super::{AppState, CanvasPanel, measure_text};
use gpui_kit::{Context, KeyDownEvent, Window};
use pg_model::{
    KindId, NodeId, Size2D,
    mindmap::{self, Direction},
};

enum Action {
    Child,
    Sibling,
    Edit,
    Move(Direction),
}

impl Action {
    fn from_key(key: &str, held: bool) -> Option<Self> {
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

    fn apply(&self, state: &mut AppState) -> Option<NodeId> {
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
        let Some(action) = Action::from_key(&event.keystroke.key, event.is_held) else {
            return false;
        };
        if !self.focus_handle.is_focused(window)
            || self.context_menu.is_some()
            || self.palette.is_some()
            || self.editor.menu.is_some()
            || self.editor.is_editing()
        {
            return false;
        }
        let target = self.state.update(cx, |state, scx| {
            let target = action.apply(state)?;
            scx.notify();
            Some(target)
        });
        if target.is_none() {
            return false;
        }
        if matches!(action, Action::Move(_)) {
            return true;
        }
        let layout = self
            .layout
            .get(self.state.read(cx), |text, size| {
                measure_text(window, text, size)
            })
            .0;
        self.editor.begin_edit_label(&layout, window, cx) || !matches!(action, Action::Edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::tests::test_state;
    use pg_model::Point2D;

    #[test]
    fn grow_and_navigate_a_branch_from_the_keyboard() {
        let mut state = test_state();
        let root = state.create_kind_at(
            KindId::from_u128(crate::node_registry::RECT),
            Point2D::ORIGIN,
        );
        state.selection.select(root);
        let mut key = |key: &str| Action::from_key(key, false)?.apply(&mut state);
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
        let child = Action::Child.apply(&mut state).unwrap();
        assert_eq!(state.camera.center, center);
        state.camera.center = Point2D::from_f64(4000., 9000.);
        assert_eq!(Action::Move(Direction::Left).apply(&mut state), Some(root));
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
        assert_eq!(Action::Child.apply(&mut state), None);
    }

    #[test]
    fn repeat_only_moves_between_existing_topics() {
        for key in ["tab", "\\", "enter"] {
            assert!(Action::from_key(key, true).is_none());
        }
        assert!(Action::from_key("right", true).is_some());
    }
}
