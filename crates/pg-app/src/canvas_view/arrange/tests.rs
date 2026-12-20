use super::*;
use crate::{
    app_state::tests::test_state,
    canvas_view::canvas_layout,
    node_registry::{NOTE, RECT, TEXT},
};
use pg_interaction::{ToolOutcome, action_names};
use pg_model::{
    Action, ActorId, AttrValue, AttributeTarget, Decision, Fixed, KindId, NodeFlags, NodeId,
    Point2D, Policy, Rect, ResolvedCommand, TransactionId, Transform2D,
};

fn add(state: &mut AppState, x: f64, y: f64) -> NodeId {
    state.create_kind_at(KindId::from_u128(RECT), Point2D::from_f64(x, y))
}

fn layout(state: &AppState) -> Document {
    canvas_layout(state, |_, _| (400., 18.))
}

fn bounds(doc: &Document, id: NodeId) -> Rect {
    doc.spatial().bounds_of(id).unwrap().rect
}

fn flag(state: &mut AppState, id: NodeId, flag: NodeFlags) {
    state.submit_payload(ResolvedCommand::SetNodeFlag {
        id,
        flag: flag.bits(),
        enabled: true,
    });
}

#[test]
fn marquee_then_arrange_is_one_undo_unit_even_after_repeating() {
    for (mode, second, third) in [
        (Arrangement::Row, (288., -50.), (104., -50.)),
        (Arrangement::Column, (-80., 74.), (-80., 198.)),
        (Arrangement::Grid, (104., -50.), (-80., 74.)),
    ] {
        let mut state = test_state();
        let a = add(&mut state, 0., 0.);
        let b = add(&mut state, 450., 50.);
        let c = add(&mut state, 80., 300.);
        let outside = add(&mut state, 900., 0.);
        state.zoom(0.5);
        state.set_canvas_origin(200., 80.);
        let start = state.screen_to_world(500., 320.);
        let end = state.screen_to_world(900., 580.);
        state.tool_pointer_down(&layout(&state), start, false);
        state.tool.pointer_move(end);
        assert_eq!(
            state.tool.pointer_up(
                &state.engine,
                &mut state.selection,
                end,
                state.actor,
                TransactionId::new(),
                &mut 0,
            ),
            ToolOutcome::SelectionChanged
        );
        let selection = state.selection.clone();
        assert_eq!(selection.len(), 3);
        assert!(!selection.contains(outside));
        assert!(selection.can_arrange(&state.engine, state.actor));
        let before = state.engine.document().clone();
        let camera = state.camera.clone();
        state.dirty = false;
        state.arrange_selection(&layout(&state), mode);
        let after = state.engine.document().clone();
        for (id, (x, y)) in [(a, (-80., -50.)), (b, second), (c, third)] {
            assert_eq!(bounds(&after, id).origin, Point2D::from_f64(x, y));
        }
        assert_eq!(after.version_of(outside), before.version_of(outside));
        assert_eq!(after.change_count(), before.change_count() + 2);
        assert_eq!(state.history.len(&after), state.history.len(&before) + 1);
        assert_eq!(state.selection, selection);
        assert_eq!(state.camera, camera);
        assert!(state.dirty);

        state.dirty = false;
        state.arrange_selection(&layout(&state), mode);
        assert_eq!(state.engine.document(), &after);
        assert!(!state.dirty);
        state.run_action(action_names::UNDO);
        assert_eq!(state.engine.nodes(), before.nodes());
        state.run_action(action_names::REDO);
        assert_eq!(state.engine.nodes(), after.nodes());
    }
}

#[test]
fn selected_group_moves_once_and_includes_protruding_measured_children() {
    let mut state = test_state();
    let first = add(&mut state, 0., 0.);
    let text = state.create_node(
        KindId::from_u128(TEXT),
        Transform2D::at(400., 200., 60., 40.),
        Some("wide"),
    );
    let last = add(&mut state, 1200., 300.);
    state.selection.select(text);
    state.run_action(action_names::GROUP);
    let group = state.selection.anchor().unwrap();
    state.selection.add(text);
    assert!(!state.selection.can_arrange(&state.engine, state.actor));
    state.selection.add(first);
    state.selection.add(last);

    let before = state.engine.document().clone();
    state.arrange_selection(&layout(&state), Arrangement::Row);
    let measured = layout(&state);
    assert_eq!(
        bounds(&measured, group).origin,
        Point2D::from_f64(104., -50.)
    );
    assert_eq!(
        bounds(&measured, text).origin,
        Point2D::from_f64(128., -26.)
    );
    assert_eq!(
        bounds(&measured, last).origin.x,
        bounds(&measured, text).max().x + Fixed::from_f64(24.)
    );
    assert_eq!(state.engine.nodes().get(text), before.nodes().get(text));
    assert_eq!(state.engine.version_of(text), before.version_of(text));
    assert_eq!(state.engine.version_of(group), before.version_of(group) + 1);
    let changes = state.engine.change_count();
    state.arrange_selection(&measured, Arrangement::Row);
    assert_eq!(state.engine.change_count(), changes);
    assert!(state.undo());
    assert_eq!(state.engine.nodes(), before.nodes());
}

#[test]
fn arranging_a_member_leaves_its_unselected_parent_and_sibling_untouched() {
    let mut state = test_state();
    let a = add(&mut state, 600., 400.);
    let b = add(&mut state, 950., 600.);
    let other = add(&mut state, -100., -100.);
    state.selection.set([a, b]);
    state.run_action(action_names::GROUP);
    let group = state.selection.anchor().unwrap();
    state.selection.set([a, other]);
    let before = state.engine.document().clone();
    state.arrange_selection(&layout(&state), Arrangement::Column);
    assert_eq!(
        bounds(&state.engine, a).origin,
        Point2D::from_f64(-180., -26.)
    );
    for id in [group, b, other] {
        assert_eq!(state.engine.version_of(id), before.version_of(id));
        assert_eq!(state.engine.nodes().get(id), before.nodes().get(id));
    }
    assert_eq!(state.engine.change_count(), before.change_count() + 1);
    assert!(state.undo());
    assert_eq!(state.engine.nodes(), before.nodes());
}

#[test]
fn an_inaccessible_group_protects_its_members_even_when_only_the_member_is_selected() {
    for restriction in [NodeFlags::LOCKED, NodeFlags::HIDDEN, NodeFlags::COLLAPSED] {
        let mut state = test_state();
        let child = add(&mut state, 200., 200.);
        let other = add(&mut state, 0., 0.);
        state.selection.select(child);
        state.run_action(action_names::GROUP);
        let group = state.selection.anchor().unwrap();
        state.selection.set([child, other]);
        let stale = layout(&state);
        flag(&mut state, group, restriction);
        let before = state.engine.document().clone();
        assert!(!state.selection.can_arrange(&state.engine, state.actor));
        state.arrange_selection(&stale, Arrangement::Row);
        state.arrange_selection(&layout(&state), Arrangement::Row);
        assert_eq!(state.engine.document(), &before);
    }
}

#[test]
fn a_collapsed_panel_reserves_only_its_displayed_height() {
    let mut state = test_state();
    let note = state.create_kind_at(KindId::from_u128(NOTE), Point2D::ORIGIN);
    let shape = add(&mut state, 500., 800.);
    flag(&mut state, note, NodeFlags::COLLAPSED);
    state.selection.set([shape, note]);
    let measured = layout(&state);
    let shown = bounds(&measured, note);
    assert!(shown.size.height < bounds(&state.engine, note).size.height);
    state.arrange_selection(&measured, Arrangement::Column);
    assert_eq!(
        bounds(&state.engine, shape).origin,
        Point2D::new(shown.origin.x, shown.max().y + Fixed::from_f64(24.))
    );
}

#[test]
fn measured_text_drives_spacing_without_overwriting_authored_size() {
    let mut state = test_state();
    let text = state.create_node(
        KindId::from_u128(TEXT),
        Transform2D::at(10., 60., 60., 32.),
        Some("wide"),
    );
    let shape = add(&mut state, 320., 90.);
    state.selection.set([shape, text]);
    let original = state.engine.nodes().get(text).unwrap().transform;
    state.arrange_selection(&layout(&state), Arrangement::Row);
    let doc = layout(&state);
    assert_eq!(bounds(&doc, text).origin, Point2D::from_f64(10., 40.));
    assert_eq!(bounds(&doc, shape).origin, Point2D::from_f64(454., 40.));
    assert_eq!(
        state.engine.nodes().get(text).unwrap().transform.size,
        original.size
    );
}

#[test]
fn locked_hidden_denied_missing_and_unrendered_nodes_neither_move_nor_take_space() {
    let mut state = test_state();
    let locked = add(&mut state, -1500., -20.);
    let hidden = add(&mut state, -1200., -30.);
    let denied = add(&mut state, -900., -40.);
    let unknown = state.create_kind_at(KindId::from_u128(999), Point2D::from_f64(-500., -500.));
    let a = add(&mut state, 0., 0.);
    let b = add(&mut state, 600., 400.);
    let neighbor = add(&mut state, 184., 0.);
    flag(&mut state, locked, NodeFlags::LOCKED);
    flag(&mut state, hidden, NodeFlags::HIDDEN);
    state.submit_payload(ResolvedCommand::SetAttribute {
        target: AttributeTarget::Node(denied),
        key: "read_only".into(),
        value: AttrValue::Bool(true),
    });
    state.engine.policies_mut().add(Policy {
        id: "read-only".into(),
        effect: Decision::Deny,
        actor: Default::default(),
        resource: [("read_only".into(), AttrValue::Bool(true))]
            .into_iter()
            .collect(),
        actions: vec![Action::Write],
    });
    state
        .selection
        .set([locked, hidden, denied, NodeId::new(), a]);
    assert!(!state.selection.can_arrange(&state.engine, state.actor));
    state.selection.add(unknown);
    state.dirty = false;
    let before = state.engine.document().clone();
    state.arrange_selection(&layout(&state), Arrangement::Grid);
    assert_eq!(state.engine.document(), &before);
    assert!(!state.dirty);

    state.selection.add(b);
    assert!(!state.selection.can_arrange(&state.engine, ActorId::new()));
    state.arrange_selection(&layout(&state), Arrangement::Row);
    assert_eq!(
        bounds(&state.engine, b).origin,
        Point2D::from_f64(104., -50.)
    );
    for id in [locked, hidden, denied, unknown, neighbor, a] {
        assert_eq!(state.engine.version_of(id), before.version_of(id));
        assert_eq!(state.engine.nodes().get(id), before.nodes().get(id));
    }
    assert!(state.edit_error.is_none());
}
