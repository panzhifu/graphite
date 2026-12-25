use super::*;
use crate::{app_state::tests::test_state, canvas_view::CanvasPanel, node_registry::IMAGE_ID};
use pg_model::{
    Attributes, Decision, NodeId, Point2D, Policy, ResolvedCommand as Cmd, Transform2D,
};
use pg_shortcuts::{Chord, Keymap, contexts};

fn shape(x: f64) -> Transform2D {
    Transform2D::at(x, 20., 180., 110.)
}
fn setup() -> (AppState, NodeId) {
    let mut s = test_state();
    s.configure_editor(&pg_config::EditorConfig {
        smart_snap: false,
        ..Default::default()
    });
    let id = s.create_node(IMAGE_ID, shape(10.), None);
    for _ in s.engine.version_of(id)..7 {
        s.submit_payload(Cmd::SetTransform {
            id,
            transform: shape(10.),
        });
    }
    assert_eq!(s.engine.version_of(id), 7);
    s.selection.select(id);
    s.dirty = false;
    (s, id)
}
fn cursor(s: &AppState) -> (usize, usize, u64) {
    (
        s.engine.event_log().len(),
        s.engine.undo_manager().len(),
        s.engine.change_count(),
    )
}
fn press(s: &mut AppState) {
    let doc = s.engine.document().clone();
    s.tool_pointer_down(&doc, Point2D::from_f64(15., 25.), false);
    s.tool.pointer_move(Point2D::from_f64(35., 25.));
}
fn release(s: &mut AppState) {
    CanvasPanel::finish_tool_drag(s, Point2D::from_f64(35., 25.));
}
fn right(s: &mut AppState) {
    let keymap = Keymap::default_keymap();
    let chord = "Shift+ArrowRight".parse::<Chord>().unwrap();
    assert!(
        keymap
            .action_for(&chord, &contexts::context(contexts::TEXT_EDIT))
            .is_none()
    );
    let action = keymap
        .action_for(&chord, &contexts::context(contexts::CANVAS))
        .unwrap();
    s.move_shortcut(shortcut_delta(action.as_str()).unwrap());
}
#[test]
fn drag_and_focused_shortcut_each_commit_one_move_with_undo_and_redo() {
    for source in [LocalSource::Drag, LocalSource::Shortcut] {
        let (mut s, id) = setup();
        let (events, history, changes) = cursor(&s);
        let (other, _) = setup();
        let untouched = cursor(&other);
        match source {
            LocalSource::Drag => {
                press(&mut s);
                assert_eq!(cursor(&s), (events, history, changes));
                release(&mut s);
                release(&mut s);
            }
            LocalSource::Shortcut => right(&mut s),
        }
        assert!(s.edit_error.is_none(), "{:?}", s.edit_error);
        assert_eq!(s.engine.nodes().get(id).unwrap().transform, shape(30.));
        assert_eq!(cursor(&s), (events + 1, history + 1, changes + 1));
        assert!(s.dirty);
        assert!(s.undo());
        assert_eq!(s.engine.nodes().get(id).unwrap().transform, shape(10.));
        assert!(s.redo());
        assert_eq!(s.engine.nodes().get(id).unwrap().transform, shape(30.));
        assert_eq!(cursor(&other), untouched);
    }
}
#[test]
fn stale_press_cancel_zero_and_replay_do_not_add_history() {
    let (mut s, id) = setup();
    let before = cursor(&s);
    press(&mut s);
    s.cancel_drag();
    release(&mut s);
    s.move_shortcut(Vector2D::ZERO);
    assert_eq!(cursor(&s), before);
    press(&mut s);
    let held = s.tool.clone();
    s.submit_payload(Cmd::SetTransform {
        id,
        transform: shape(15.),
    });
    let before = cursor(&s);
    s.tool = held;
    release(&mut s);
    assert_eq!(cursor(&s), before);
    assert_eq!(s.edit_error.as_ref().unwrap().code, ErrorCode::StaleData);
    assert_eq!(s.engine.nodes().get(id).unwrap().transform, shape(15.));
    press(&mut s);
    let request = s.tool.finish_moves(Point2D::from_f64(35., 25.)).unwrap();
    assert_eq!(request[0].expected_version, s.engine.version_of(id));
    s.move_local(LocalSource::Drag, request.clone());
    let committed = cursor(&s);
    assert_eq!(committed.0, before.0 + 1);
    s.move_local(LocalSource::Drag, request);
    assert_eq!(cursor(&s), committed);
}
#[test]
fn revocation_during_drag_and_locked_shortcut_cannot_move() {
    for action in [Action::Read, Action::Write] {
        let (mut s, _) = setup();
        let before = cursor(&s);
        press(&mut s);
        s.engine.policies_mut().add(Policy {
            id: "revoked".into(),
            effect: Decision::Deny,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![action],
        });
        release(&mut s);
        assert_eq!(
            s.edit_error.as_ref().unwrap().code,
            ErrorCode::PermissionDenied
        );
        right(&mut s);
        assert_eq!(cursor(&s), before);
        assert!(!s.dirty);
    }
    let (mut s, id) = setup();
    s.submit_payload(Cmd::SetNodeFlag {
        id,
        flag: NodeFlags::LOCKED.bits(),
        enabled: true,
    });
    let before = cursor(&s);
    right(&mut s);
    assert_eq!(cursor(&s), before);
}
#[test]
fn collision_push_and_parent_fit_remain_atomic() {
    let (mut s, id) = setup();
    let other = s.create_node(IMAGE_ID, shape(192.), None);
    s.selection.select(id);
    let history = cursor(&s).1;
    right(&mut s);
    assert_eq!(s.engine.nodes().get(id).unwrap().transform, shape(30.));
    assert!(
        s.engine
            .nodes()
            .get(other)
            .unwrap()
            .transform
            .position
            .x
            .to_f64()
            > 192.
    );
    assert_eq!(cursor(&s).1, history + 1);
    assert!(s.undo());
    assert_eq!(s.engine.nodes().get(other).unwrap().transform, shape(192.));
    let group = s.create_node(pg_model::GROUP_KIND, shape(520.), None);
    let child = s.create_measured_grouped(IMAGE_ID, Point2D::from_f64(610., 75.), group);
    s.selection.select(child);
    let before = s.engine.nodes().get(group).unwrap().transform;
    let position = s.engine.spatial().bounds_of(child).unwrap().rect.origin;
    let history = cursor(&s).1;
    right(&mut s);
    assert_eq!(cursor(&s).1, history + 1);
    assert_eq!(
        s.engine.spatial().bounds_of(child).unwrap().rect.origin,
        position.translate(Vector2D::from_f64(20., 0.))
    );
    assert!(s.undo());
    assert_eq!(s.engine.nodes().get(group).unwrap().transform, before);
    assert_eq!(
        s.engine.spatial().bounds_of(child).unwrap().rect.origin,
        position
    );
}
#[cfg(feature = "agent")]
#[test]
fn split_panes_share_tools_and_revoke_old_generations() {
    use pg_agent_canvas_host::{CallSource, Caller};
    use std::sync::Arc;
    let (s, _) = setup();
    let other = s.fork_for_pane(s.actor);
    let caller = Caller {
        actor: s.actor,
        document_id: s.engine.id,
        source: CallSource::Drag,
    };
    let first = s.tools.agent().registry();
    assert!(Arc::ptr_eq(&first, &other.tools.agent().registry()));
    assert_eq!(first.discover(caller).len(), 1);
    s.tools.set_permission("deny");
    assert!(first.discover(caller).is_empty());
    let current = other.tools.agent().registry();
    s.tools.set_permission("deny");
    assert!(Arc::ptr_eq(&current, &s.tools.agent().registry()));
    s.tools.plugins(Vec::new());
    assert!(current.discover(caller).is_empty());
    assert!(!Arc::ptr_eq(&current, &s.tools.agent().registry()));
}
