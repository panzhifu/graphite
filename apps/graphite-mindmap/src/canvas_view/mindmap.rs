use std::sync::Arc;

use super::{AppState, CanvasPanel, measure_text};
use crate::mindmap::{self, Direction};
use gpui_kit::{Context, KeyDownEvent, Modifiers, MouseDownEvent, Window};
use pg_model::{Document, NodeId, Size2D};

enum Action {
    Child,
    Sibling,
    Edit,
    Move(Direction),
    LayoutRight,
}

fn can_move_topics(state: &AppState) -> bool {
    !state.tool.is_dragging()
        && state.resize.is_none()
        && !state.wiring.active()
        && state.slider.is_none()
        && state.create_start.is_none()
        && !state.panning
        && state.preview_transforms.is_empty()
}

impl Action {
    fn from_event(event: &KeyDownEvent, editing: bool) -> Option<Self> {
        if editing || event.prefer_character_input {
            return None;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let held = event.is_held;
        if modifiers == Modifiers::shift() {
            return (!held && key == "tab").then_some(Self::Sibling);
        }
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
            "left" if !modifiers.shift => Self::Move(Direction::Left),
            "right" if !modifiers.shift => Self::Move(Direction::Right),
            "up" if !modifiers.shift => Self::Move(Direction::Up),
            "down" if !modifiers.shift => Self::Move(Direction::Down),
            _ => return None,
        })
    }

    fn apply(
        &self,
        state: &mut AppState,
        layout: impl FnOnce(&AppState) -> Arc<Document>,
    ) -> Option<NodeId> {
        if state.selection.len() != 1
            || state.resize.is_some()
            || state.wiring.slicing()
            || state.tool.is_moving_subtree()
            || state.slider.is_some()
        {
            return None;
        }
        let current = state.selection.anchor()?;
        if !state.engine.is_node_visible(current) || state.read_only(current) {
            return None;
        }
        let kind = graphite_notes::SIMPLE_NOTE_KIND;
        let target = match self {
            Self::Child => state.create_child_node(current, kind)?,
            Self::Sibling => state.create_sibling_node(current, kind)?,
            Self::Edit => current,
            Self::Move(direction) => mindmap::navigate(&state.engine, current, *direction)?,
            Self::LayoutRight => {
                if !can_move_topics(state) {
                    return None;
                }
                let commands =
                    mindmap::layout_right(&state.engine, current, layout(state).spatial())?;
                if commands
                    .iter()
                    .any(|command| state.moves_placeholder(command))
                {
                    return None;
                }
                if !commands.is_empty() {
                    state.submit_payloads(commands);
                }
                return Some(current);
            }
        };
        state.selection.select(target);
        if let Some(bounds) = state.engine.spatial().bounds_of(target) {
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
    pub(super) fn handle_subtree_press(
        &mut self,
        event: &MouseDownEvent,
        layout: &Document,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.modifiers != Modifiers::secondary_key(cx) {
            return false;
        }
        let state = self.state.read(cx);
        if state.tool.tool() != pg_interaction::ToolKind::Select
            || state.create_kind != crate::app_state::CreateKind::None
        {
            return false;
        }
        self.empty_click.clear();
        if !self.focus_handle.is_focused(window)
            || self.editor.is_editing()
            || self.find.is_some()
            || self.palette.is_some()
            || self.editor.menu.is_some()
            || self.right_press.is_some()
            || !can_move_topics(state)
        {
            return true;
        }
        let position = (event.position.x.as_f32(), event.position.y.as_f32());
        let at = state.screen_to_world(position.0, position.1);
        if state
            .selection
            .anchor()
            .is_some_and(|id| state.read_only(id))
            || self.editor.press(layout, position, window, cx)
        {
            return true;
        }
        self.state.update(cx, |state, scx| {
            if state
                .tool
                .begin_subtree_move(&state.engine, layout, &state.selection, at)
            {
                state.edit_error = None;
                scx.notify();
            }
        });
        true
    }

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
    use pg_interaction::wires::WireLayout;
    use pg_model::{
        DEFAULT_EDGE_KIND, EdgeId, Fixed, KindId, NodeFlags, Point2D, ResolvedCommand, Transform2D,
        ports,
    };

    fn branch_edges(
        document: &pg_model::Document,
        source: pg_model::NodeId,
        target: pg_model::NodeId,
    ) -> Vec<&pg_model::Edge> {
        document
            .edges()
            .iter()
            .filter_map(|(_, edge)| {
                (edge.kind == mindmap::BRANCH && edge.source == source && edge.target == target)
                    .then_some(edge)
            })
            .collect()
    }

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
    fn new_topics_use_portless_simple_note_nodes_and_node_to_node_branches() {
        let mut state = test_state();
        let root = state.create_kind_at(graphite_notes::SIMPLE_NOTE_KIND, Point2D::ORIGIN);
        state.selection.select(root);
        let child = Action::Child.apply(&mut state, measured).unwrap();
        let sibling = Action::Sibling.apply(&mut state, measured).unwrap();

        let node = state.engine.nodes().get(child).unwrap();
        assert_eq!(node.kind, graphite_notes::SIMPLE_NOTE_KIND);
        assert!(!node.has_ports());
        assert_eq!(
            node.attributes.get(ports::PORTS),
            Some(&pg_model::AttrValue::Ports(Vec::new()))
        );
        assert!(node.attributes.get(ports::ENDPOINTS).is_none());
        assert!(!state.engine.nodes().get(sibling).unwrap().has_ports());

        let branches = branch_edges(&state.engine, root, child);
        assert_eq!(branches.len(), 1);
        assert_eq!(branches[0].source, root);
        assert_eq!(branches[0].target, child);
        assert!(branches[0].port_pair().is_none());
        assert!(branches[0].attributes.get(ports::PORTS).is_none());
        assert!(branches[0].attributes.get(ports::ENDPOINTS).is_none());
        assert_eq!(branch_edges(&state.engine, root, sibling).len(), 1);
        assert_eq!(mindmap::parent(&state.engine, child), Some(root));
        assert_eq!(mindmap::parent(&state.engine, sibling), Some(root));
        assert_eq!(
            mindmap::navigate(&state.engine, root, Direction::Right),
            Some(child)
        );

        let layout = measured(&state);
        assert!(
            WireLayout::new(&layout, state.camera.scale)
                .ports
                .is_empty()
        );
    }

    #[test]
    fn plain_cross_links_stay_out_of_branches_and_preserve_tree_navigation() {
        let mut state = test_state();
        let kind = KindId::from_u128(crate::node_registry::IMAGE);
        let root = state.create_kind_at(kind, Point2D::ORIGIN);
        let child = state.create_child_node(root, kind).unwrap();
        let leaf = state.create_child_node(child, kind).unwrap();
        let other = state.create_kind_at(kind, Point2D::from_f64(-400., 0.));
        state.submit_payload(ResolvedCommand::AddEdge {
            id: EdgeId::new(),
            kind: DEFAULT_EDGE_KIND,
            source: leaf,
            target: other,
        });
        state.submit_payload(ResolvedCommand::AddEdge {
            id: EdgeId::new(),
            kind: DEFAULT_EDGE_KIND,
            source: root,
            target: other,
        });

        let plain = |source, target| {
            state
                .engine
                .edges()
                .iter()
                .find_map(|(id, edge)| {
                    (edge.kind == DEFAULT_EDGE_KIND
                        && edge.source == source
                        && edge.target == target)
                        .then_some((id, edge))
                })
                .unwrap()
        };
        let (cross_id, cross) = plain(leaf, other);
        assert!(cross.port_pair().is_none());
        assert!(cross.attributes.get(ports::ENDPOINTS).is_none());
        assert_eq!(cross.kind, DEFAULT_EDGE_KIND);
        let (shortcut_id, _) = plain(root, other);
        assert_ne!(cross_id, shortcut_id);
        assert_eq!(state.engine.edges().iter().count(), 4);
        assert_eq!(
            state
                .engine
                .edges()
                .iter()
                .filter(|(_, e)| e.kind == DEFAULT_EDGE_KIND)
                .count(),
            2
        );
        assert_eq!(mindmap::parent(&state.engine, child), Some(root));
        assert_eq!(mindmap::parent(&state.engine, leaf), Some(child));
        assert_eq!(mindmap::parent(&state.engine, other), None);
        assert_eq!(
            mindmap::navigate(&state.engine, root, Direction::Right),
            Some(child)
        );
        assert_eq!(
            mindmap::navigate(&state.engine, child, Direction::Right),
            Some(leaf)
        );
        assert_eq!(
            mindmap::navigate(&state.engine, child, Direction::Left),
            Some(root)
        );
        assert_eq!(
            mindmap::navigate(&state.engine, leaf, Direction::Left),
            Some(child)
        );
        assert_eq!(
            mindmap::navigate(&state.engine, leaf, Direction::Right),
            None
        );
        assert!(branch_edges(&state.engine, leaf, other).is_empty());
        assert!(branch_edges(&state.engine, root, other).is_empty());

        let event = key_event("F", Modifiers::alt() | Modifiers::shift(), false);
        let before = state.engine.edges().clone();
        let transforms = |s: &AppState| {
            [root, child, leaf, other].map(|id| s.engine.nodes().get(id).unwrap().transform)
        };
        let before_transforms = transforms(&state);
        let shortcut = Action::from_event(&event, false).unwrap();
        assert_eq!(shortcut.apply(&mut state, measured), Some(leaf));
        assert_eq!(state.engine.edges(), &before);
        assert_ne!(transforms(&state)[1..3], before_transforms[1..3]);
        assert_eq!(transforms(&state)[3], before_transforms[3]);
        assert_eq!(
            mindmap::navigate(&state.engine, child, Direction::Right),
            Some(leaf)
        );
    }

    #[test]
    fn grow_and_navigate_a_branch_from_the_keyboard() {
        let mut state = test_state();
        let root = state.create_kind_at(
            KindId::from_u128(crate::node_registry::IMAGE),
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
            KindId::from_u128(crate::node_registry::IMAGE),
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
                .engine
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
        assert!(
            Action::from_event(&key_event("right", Modifiers::shift(), false), false).is_none()
        );
        assert!(matches!(
            Action::from_event(&key_event("tab", Modifiers::shift(), false), false),
            Some(Action::Sibling)
        ));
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
        let kind = KindId::from_u128(crate::node_registry::IMAGE);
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
                .map(|id| s.engine.nodes().get(id).unwrap().transform)
        };
        let before = transforms(&state);
        let edges = state.engine.edges().clone();
        let history = state.engine.undo_manager().len();
        let center = state.camera.center;
        state.dirty = false;
        assert_eq!(shortcut(&mut state), Some(leaf));
        assert!(state.dirty);
        assert_eq!(state.camera.center, center);
        assert_eq!(state.selection.anchor(), Some(leaf));
        assert_eq!(state.engine.undo_manager().len(), history + 1);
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
        assert_eq!(state.engine.edges(), &edges);
        state.dirty = false;
        assert_eq!(shortcut(&mut state), Some(leaf));
        assert!(!state.dirty);
        assert_eq!(state.engine.undo_manager().len(), history + 1);
        assert!(state.undo());
        assert_eq!(transforms(&state), before);
        assert!(state.redo());
        assert_eq!(transforms(&state), after);
        assert_eq!(state.engine.edges(), &edges);
    }

    #[test]
    fn subtree_preview_and_release_preserve_cross_links_sizes_and_stationary_topics() {
        use pg_interaction::wires::WireLayout;
        use pg_model::Vector2D;

        let mut state = test_state();
        let kind = KindId::from_u128(crate::node_registry::IMAGE);
        let root = state.create_kind_at(kind, Point2D::ORIGIN);
        let selected = state.create_child_node(root, kind).unwrap();
        let sibling = state.create_child_node(root, kind).unwrap();
        let a = state.create_child_node(selected, kind).unwrap();
        let b = state.create_child_node(selected, kind).unwrap();
        let leaf = state.create_child_node(b, kind).unwrap();
        state.set_node_text(selected, "wider than the stored topic");
        let other = state.create_kind_at(kind, Point2D::from_f64(260., 420.));
        let outside = state.create_child_node(other, kind).unwrap();
        let link = EdgeId::new();
        for (id, source, target) in [(link, leaf, sibling), (EdgeId::new(), a, outside)] {
            state.submit_payload(ResolvedCommand::AddEdge {
                id,
                kind,
                source,
                target,
            });
        }
        state.selection.select(selected);
        state.dirty = false;
        let before = state.engine.document().clone();
        let layout = measured(&state);
        let center = |id| layout.spatial().bounds_of(id).unwrap().rect.center();
        let start = center(selected) + Vector2D::from_f64(50., 0.);
        assert!(
            !before
                .spatial()
                .bounds_of(selected)
                .unwrap()
                .rect
                .contains(start)
        );
        assert!(
            state
                .tool
                .begin_subtree_move(&state.engine, &layout, &state.selection, start)
        );
        for action in [
            Action::Child,
            Action::Edit,
            Action::Move(Direction::Right),
            Action::LayoutRight,
        ] {
            assert_eq!(action.apply(&mut state, measured), None);
        }
        let delta = center(selected).vector_to(center(other));
        let end = start + delta;
        for at in [center(sibling), end + Vector2D::from_f64(73., 19.), end] {
            CanvasPanel::apply_outcome(state.tool.pointer_move(at), &mut state);
        }
        assert_eq!(state.engine.document(), &before);
        assert!(!state.dirty);
        assert_eq!(state.preview_transforms.len(), 4);
        for id in [selected, a, b, leaf] {
            let mut expected = before.nodes().get(id).unwrap().transform;
            expected.position = expected.position + delta;
            assert_eq!(state.preview_transforms[&id], expected);
        }
        let preview = measured(&state);
        let wires = WireLayout::new(&preview, state.camera.scale);
        assert_eq!(wires.paths[&link].first(), Some(&(center(leaf) + delta)));
        assert_eq!(wires.paths[&link].last(), Some(&center(sibling)));
        CanvasPanel::finish_tool_drag(&mut state, end);
        assert!(state.preview_transforms.is_empty());
        assert_eq!(state.selection.to_vec(), [selected]);
        assert_eq!(state.engine.edges(), before.edges());
        assert_eq!(
            state.engine.undo_manager().len(),
            before.undo_manager().len() + 1
        );
        let after = measured(&state);
        assert_eq!(
            WireLayout::new(&after, state.camera.scale).paths,
            wires.paths
        );
        for id in [selected, a, b, leaf, root, sibling, other, outside] {
            let mut expected = before.nodes().get(id).unwrap().transform;
            if [selected, a, b, leaf].contains(&id) {
                expected.position = expected.position + delta;
            }
            assert_eq!(state.engine.nodes().get(id).unwrap().transform, expected);
            assert_eq!(
                preview.spatial().bounds_of(id),
                after.spatial().bounds_of(id)
            );
        }
        assert!(state.undo());
        assert_eq!(state.engine.nodes(), before.nodes());
        assert!(state.redo());
        assert_eq!(measured(&state).nodes(), preview.nodes());
    }

    #[test]
    fn layout_skips_multiple_selection_previews_and_locked_siblings_without_edits() {
        let mut state = test_state();
        let kind = KindId::from_u128(crate::node_registry::IMAGE);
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
        let before = state.engine.document().clone();
        state.dirty = false;
        assert_eq!(Action::LayoutRight.apply(&mut state, measured), None);
        assert_eq!(state.engine.document(), &before);
        assert_eq!(state.selection.anchor(), Some(current));
        assert!(!state.dirty);
    }

    #[test]
    fn unknown_kind_stays_read_only_across_canvas_and_map_actions() {
        let mut state = test_state();
        let kind = KindId::from_u128(90101);
        let root = state.create_kind_at(graphite_notes::SIMPLE_NOTE_KIND, Point2D::ORIGIN);
        let unknown = state.create_child_node(root, kind).unwrap();
        state.submit_payload(pg_model::ResolvedCommand::SetNodeContent {
            id: unknown,
            content: pg_model::NodeContent::new(42, vec![0xff, 0, 0xfe]),
            expected_version: state.engine.version_of(unknown),
        });
        state.selection.select(unknown);
        let before = state.engine.document().clone();
        assert!(state.read_only(unknown));
        assert!(crate::resize::handles(&state, &measured(&state)).is_none());
        for action in [
            Action::Child,
            Action::Edit,
            Action::Sibling,
            Action::LayoutRight,
        ] {
            assert_eq!(action.apply(&mut state, measured), None);
        }
        state.run_action(pg_interaction::action_names::DELETE);
        assert!(state.cut_selection().is_none());
        assert!(state.copy_selection().is_some());
        state.selection.select(root);
        let layout = measured(&state);
        let at = layout.spatial().bounds_of(root).unwrap().rect.center();
        assert!(
            state
                .tool
                .begin_subtree_move(&state.engine, &layout, &state.selection, at)
        );
        let end = Point2D::from_f64(50., 70.);
        CanvasPanel::apply_outcome(state.tool.pointer_move(end), &mut state);
        assert!(state.preview_transforms.is_empty());
        assert!(!state.tool.is_dragging());
        CanvasPanel::finish_tool_drag(&mut state, end);
        assert_eq!(state.engine.document(), &before);
    }
}
