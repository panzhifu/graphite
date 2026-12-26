use super::*;
use crate::app_state::tests::test_state;
use gpui_kit::Keystroke;
use pg_model::{KindId, NodeId, Point2D};
use pg_shortcuts::Keymap;

fn combo(key: &str, modifiers: gpui_kit::Modifiers) -> KeyCombo {
    shortcut_combo(&Keystroke {
        key: key.into(),
        key_char: None,
        modifiers,
    })
    .unwrap()
}

#[test]
fn gpui_arrows_resolve_only_with_shift_in_canvas() {
    let keymap = Keymap::default_keymap();
    let canvas = contexts::context(contexts::CANVAS);
    for (key, action) in [
        ("left", keys::MOVE_LEFT),
        ("right", keys::MOVE_RIGHT),
        ("up", keys::MOVE_UP),
        ("down", keys::MOVE_DOWN),
    ] {
        let shifted = combo(key, gpui_kit::Modifiers::shift());
        assert_eq!(
            shifted,
            combo(&format!("arrow{key}"), gpui_kit::Modifiers::shift())
        );
        let chord = Chord::single(shifted);
        assert_eq!(keymap.action_for(&chord, &canvas).unwrap().as_str(), action);
        assert!(
            keymap
                .action_for(&chord, &contexts::context(contexts::TEXT_EDIT))
                .is_none()
        );
        assert!(
            keymap
                .action_for(&Chord::single(combo(key, Default::default())), &canvas)
                .is_none()
        );
    }
}

fn press(state: &mut AppState, keymap: &Keymap, key: &str) -> bool {
    let chord = Chord::single(combo(key, gpui_kit::Modifiers::shift()));
    let Some(delta) = keymap
        .action_for(&chord, &contexts::context(contexts::CANVAS))
        .and_then(|action| shortcut_delta(action.as_str()))
    else {
        return false;
    };
    move_selection(state, delta, |_, _| (80., 20.))
}

fn setup() -> (AppState, NodeId) {
    let mut state = test_state();
    state.show_welcome = false;
    let root = state.create_kind_at(
        KindId::from_u128(crate::node_registry::IMAGE),
        Point2D::ORIGIN,
    );
    state.selection.select(root);
    state.dirty = false;
    (state, root)
}

#[test]
fn each_direction_moves_twenty_units_in_one_undo_step() {
    let (mut state, root) = setup();
    let original = state.engine.nodes().get(root).unwrap().transform;
    let history = state.engine.undo_manager().len();
    let keymap = Keymap::default_keymap();
    for (key, x, y) in [
        ("up", 0., -20.),
        ("down", 0., 20.),
        ("left", -20., 0.),
        ("right", 20., 0.),
    ] {
        assert!(press(&mut state, &keymap, key));
        let mut expected = original;
        expected.position = original.position + Vector2D::from_f64(x, y);
        assert_eq!(state.engine.nodes().get(root).unwrap().transform, expected);
        assert_eq!(state.engine.undo_manager().len(), history + 1);
        assert!(state.dirty);
        state.run_action(pg_interaction::action_names::UNDO);
        assert_eq!(state.engine.nodes().get(root).unwrap().transform, original);
        assert_eq!(state.engine.undo_manager().len(), history);
    }
}

#[test]
fn custom_binding_moves_overlapping_subtrees_once_and_replays() {
    let (mut state, root) = setup();
    let kind = KindId::from_u128(crate::node_registry::IMAGE);
    let child = state.create_child_node(root, kind).unwrap();
    let leaf = state.create_child_node(child, kind).unwrap();
    state.selection.set([root, child]);
    let before = state.engine.document().clone();
    let mut keymap = Keymap::new();
    keymap
        .bind(
            "Shift+ArrowLeft".parse().unwrap(),
            keys::action(keys::MOVE_RIGHT),
            contexts::context(contexts::CANVAS),
        )
        .unwrap();
    assert!(!press(&mut state, &keymap, "right"));
    assert!(press(&mut state, &keymap, "left"));
    let moved = state.engine.document().clone();
    assert_eq!(moved.undo_manager().len(), before.undo_manager().len() + 1);
    assert_eq!(moved.principals(), before.principals());
    assert_eq!(moved.policies(), before.policies());
    assert_eq!(moved.local_actor(), before.local_actor());
    for id in [root, child, leaf] {
        let mut expected = before.nodes().get(id).unwrap().transform;
        expected.position = expected.position + Vector2D::from_f64(20., 0.);
        assert_eq!(moved.nodes().get(id).unwrap().transform, expected);
    }
    state.run_action(pg_interaction::action_names::UNDO);
    for id in [root, child, leaf] {
        assert_eq!(
            state.engine.nodes().get(id).unwrap().transform,
            before.nodes().get(id).unwrap().transform
        );
    }
    state.run_action(pg_interaction::action_names::REDO);
    for id in [root, child, leaf] {
        assert_eq!(
            state.engine.nodes().get(id).unwrap().transform,
            moved.nodes().get(id).unwrap().transform
        );
    }
}

#[test]
fn denied_write_or_wrong_local_actor_cannot_move_or_change_authority() {
    let (mut state, _) = setup();
    let keymap = Keymap::default_keymap();
    let actor = state.actor;
    state.actor = pg_model::ActorId::from_u128(99);
    let before = state.engine.document().clone();
    assert!(!press(&mut state, &keymap, "left"));
    assert_eq!(state.engine.document(), &before);
    state.actor = actor;
    state.engine.policies_mut().add(pg_model::Policy {
        id: "no-move".into(),
        effect: pg_model::Decision::Deny,
        actor: Default::default(),
        resource: Default::default(),
        actions: vec![pg_model::Action::Write],
    });
    let before = state.engine.document().clone();
    assert!(!press(&mut state, &keymap, "right"));
    assert_eq!(state.engine.document(), &before);
    assert!(!state.dirty);
    assert!(state.company.session.borrow().is_none());
    assert!(state.company.desk.borrow().is_none());
}

#[test]
fn empty_and_zero_moves_preserve_redo_and_leave_drag_alone() {
    let (mut state, root) = setup();
    let keymap = Keymap::default_keymap();
    assert!(press(&mut state, &keymap, "left"));
    assert!(state.undo());
    state.dirty = false;
    let before = state.engine.document().clone();
    assert!(!move_selection(
        &mut state,
        Vector2D::ZERO,
        |_, _| unreachable!()
    ));
    state.selection.clear();
    assert!(!press(&mut state, &keymap, "up"));
    state.selection.select(root);
    let center = before.spatial().bounds_of(root).unwrap().rect.center();
    state.tool_pointer_down(&before, center, false);
    assert!(state.tool.is_dragging());
    assert!(!press(&mut state, &keymap, "down"));
    assert!(state.tool.is_dragging());
    assert_eq!(state.engine.document(), &before);
    assert!(!state.dirty);
    assert!(state.redo());
}

#[test]
fn stale_move_is_rejected_without_losing_the_new_edit() {
    let (mut state, root) = setup();
    let ToolOutcome::Commands(commands) = crate::mindmap::plan_shortcut_move(
        &state.engine,
        &state.selection,
        state.actor,
        Vector2D::from_f64(20., 0.),
        state.collision_options,
        || unreachable!(),
        |_| false,
    ) else {
        panic!("expected a local move")
    };
    assert!(press(&mut state, &Keymap::default_keymap(), "up"));
    let before = state.engine.document().clone();
    state.commit_exact_commands(commands);
    assert!(state.edit_error.is_some());
    assert_eq!(
        state.engine.nodes().get(root).unwrap().transform,
        before.nodes().get(root).unwrap().transform
    );
    assert_eq!(
        state.engine.undo_manager().len(),
        before.undo_manager().len()
    );
}
