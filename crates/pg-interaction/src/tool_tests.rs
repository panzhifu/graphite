use super::*;
use pg_model::{
    Action, ActorId, AttrValue, Attributes, Decision, DocumentId, KindId, Policy, Principal,
    PrincipalKind, ResolvedCommand,
};

fn document_with_two_nodes() -> Document {
    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    let mut principal = Principal::new(actor, PrincipalKind::Agent);
    principal
        .attributes
        .insert("role", AttrValue::Str("test".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "allow".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write],
    });
    let tx = TransactionId::from_u128(1);
    document
        .commit(pg_model::Transaction::new(
            tx,
            actor,
            vec![
                Command::new(
                    EventId::new(),
                    tx,
                    actor,
                    Revision::new(1, actor),
                    vec![],
                    ResolvedCommand::AddNode {
                        id: NodeId::from_u128(1),
                        kind: KindId::from_u128(1),
                        parent: None,
                        position: 0,
                        transform: Transform2D::at(0.0, 0.0, 10.0, 10.0),
                    },
                ),
                Command::new(
                    EventId::new(),
                    tx,
                    actor,
                    Revision::new(2, actor),
                    vec![],
                    ResolvedCommand::AddNode {
                        id: NodeId::from_u128(2),
                        kind: KindId::from_u128(1),
                        parent: None,
                        position: 1,
                        transform: Transform2D::at(50.0, 50.0, 10.0, 10.0),
                    },
                ),
            ],
        ))
        .unwrap();
    document
}

#[test]
fn click_selects_node() {
    let document = document_with_two_nodes();
    let mut selection = Selection::new();
    let mut tool = ToolState::new();
    let outcome = tool.pointer_down(
        &document,
        &mut selection,
        Point2D::from_f64(5.0, 5.0),
        false,
    );
    assert_eq!(outcome, ToolOutcome::SelectionChanged);
    assert_eq!(selection.to_vec(), vec![NodeId::from_u128(1)]);
}

#[test]
fn marquee_selects_intersecting_nodes() {
    let document = document_with_two_nodes();
    let mut selection = Selection::new();
    let mut tool = ToolState::new();
    tool.pointer_down(
        &document,
        &mut selection,
        Point2D::from_f64(-1.0, -1.0),
        false,
    );
    tool.pointer_up(
        &document,
        &mut selection,
        Point2D::from_f64(60.0, 60.0),
        ActorId::from_u128(1),
        TransactionId::from_u128(2),
        &mut 0,
    );
    assert_eq!(
        selection.to_vec(),
        vec![NodeId::from_u128(1), NodeId::from_u128(2)]
    );
}

#[test]
fn drag_produces_transform_commands() {
    let document = document_with_two_nodes();
    let mut selection = Selection::new();
    let mut tool = ToolState::new();
    let actor = ActorId::from_u128(1);
    tool.pointer_down(
        &document,
        &mut selection,
        Point2D::from_f64(5.0, 5.0),
        false,
    );
    let outcome = tool.pointer_up(
        &document,
        &mut selection,
        Point2D::from_f64(25.0, 35.0),
        actor,
        TransactionId::from_u128(3),
        &mut 0,
    );
    let ToolOutcome::Commands(commands) = outcome else {
        panic!("expected move commands");
    };
    assert_eq!(commands.len(), 1);
    match &commands[0].payload {
        ResolvedCommand::SetTransform { id, transform } => {
            assert_eq!(*id, NodeId::from_u128(1));
            assert_eq!(transform.position, Point2D::from_f64(20.0, 30.0));
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn drag_rejects_when_write_permission_is_denied() {
    let mut document = document_with_two_nodes();
    document.policies_mut().add(Policy {
        id: "deny-write".into(),
        effect: Decision::Deny,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Write],
    });
    let mut selection = Selection::new();
    let mut tool = ToolState::new();
    tool.pointer_down(
        &document,
        &mut selection,
        Point2D::from_f64(5.0, 5.0),
        false,
    );
    let outcome = tool.pointer_up(
        &document,
        &mut selection,
        Point2D::from_f64(25.0, 35.0),
        ActorId::from_u128(1),
        TransactionId::from_u128(3),
        &mut 0,
    );
    match outcome {
        ToolOutcome::Rejected { code, .. } => {
            assert_eq!(code, pg_error::ErrorCode::PermissionDenied);
        }
        other => panic!("expected a rejected move, got {other:?}"),
    }
}

#[test]
fn drag_preview_follows_pointer_without_mutating_document() {
    let document = document_with_two_nodes();
    let original = document
        .nodes()
        .get(NodeId::from_u128(1))
        .unwrap()
        .transform;
    let mut selection = Selection::new();
    let mut tool = ToolState::new();
    tool.pointer_down(
        &document,
        &mut selection,
        Point2D::from_f64(5.0, 5.0),
        false,
    );

    let outcome = tool.pointer_move(Point2D::from_f64(25.0, 35.0));
    let ToolOutcome::PreviewTransform(previews) = outcome else {
        panic!("expected preview transforms");
    };
    assert_eq!(previews.len(), 1);
    let (id, transform) = previews[0];
    assert_eq!(id, NodeId::from_u128(1));
    assert_eq!(transform.position, Point2D::from_f64(20.0, 30.0));
    // The committed document is untouched during preview.
    assert_eq!(
        document
            .nodes()
            .get(NodeId::from_u128(1))
            .unwrap()
            .transform,
        original
    );
}

#[test]
fn hand_tool_produces_camera_pan() {
    let document = document_with_two_nodes();
    let mut selection = Selection::new();
    let mut tool = ToolState::new();
    tool.set_tool(ToolKind::Hand);
    tool.pointer_down(
        &document,
        &mut selection,
        Point2D::from_f64(100.0, 100.0),
        false,
    );
    tool.pointer_move(Point2D::from_f64(120.0, 90.0));
    let outcome = tool.pointer_up(
        &document,
        &mut selection,
        Point2D::from_f64(120.0, 90.0),
        ActorId::from_u128(1),
        TransactionId::from_u128(9),
        &mut 0,
    );
    assert_eq!(
        outcome,
        ToolOutcome::CameraPan(pg_geometry::Vector2D::from_f64(20.0, -10.0))
    );
}

#[test]
fn fast_drag_keeps_pushed_neighbour_on_retreat_and_release() {
    let mut doc = document_with_two_nodes();
    let b = NodeId::from_u128(2);
    doc.preview_transform(b, Transform2D::at(50., 0., 10., 10.));
    let mut tool = ToolState::new();
    // This test verifies collision propagation, not snapping.
    tool.set_snap_settings(crate::snap::SnapSettings {
        enabled: false,
        ..Default::default()
    });
    let mut selection = Selection::new();
    tool.pointer_down(&doc, &mut selection, Point2D::from_f64(5., 5.), false);
    tool.pointer_move(Point2D::from_f64(105., 5.));
    let end = Point2D::from_f64(25., 5.);
    let ToolOutcome::PreviewTransform(preview) = tool.pointer_move(end) else {
        panic!()
    };
    assert!(
        preview
            .iter()
            .any(|(id, t)| *id == b && t.position.x.to_f64() == 110.)
    );
    let ToolOutcome::Commands(commands) = tool.pointer_up(
        &doc,
        &mut selection,
        end,
        ActorId::from_u128(1),
        TransactionId::new(),
        &mut 0,
    ) else {
        panic!()
    };
    assert_eq!(commands.len(), preview.len());
    for cmd in commands {
        let ResolvedCommand::SetTransform { id, transform } = cmd.payload else {
            panic!()
        };
        assert!(preview.contains(&(id, transform)));
    }
}

#[test]
fn focused_shortcut_moves_twenty_with_the_same_read_set_as_drag() {
    use pg_model::{Fixed, Transaction, Vector2D};
    let mut doc = document_with_two_nodes();
    let actor = doc.local_actor();
    let id = NodeId::from_u128(1);
    let from = Transform2D::at(10., 20., 140., 90.);
    for n in 3..=8 {
        let tx = TransactionId::new();
        doc.commit_silent(Transaction::new(
            tx,
            actor,
            vec![Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(n, actor),
                vec![],
                ResolvedCommand::SetTransform {
                    id,
                    transform: from,
                },
            )],
        ))
        .unwrap();
    }
    assert_eq!(doc.version_of(id), 7);
    let op = OperationId::new();
    let delta = Vector2D::new(Fixed::from_f64(20.), Fixed::ZERO);
    let MoveNodeOutcome::Planned(plan) = plan_move_shortcut(&doc, actor, op, id, delta).unwrap()
    else {
        panic!("expected move")
    };
    assert_eq!(plan.operation_id, op);
    assert_eq!(plan.expected_version, 7);
    assert_eq!(plan.to, Transform2D::at(30., 20., 140., 90.));
    let tx = TransactionId::new();
    let mut seq = doc.lamport();
    let ToolOutcome::Commands(commands) =
        move_commands(&doc, [(id, plan.to)].into_iter(), actor, tx, &mut seq)
    else {
        panic!("expected commands")
    };
    assert_eq!(commands[0].reads, vec![plan.read_set.clone()]);
    assert_eq!(commands[0].payload, plan.command);
    let count = doc.undo_manager().len();
    let events = doc.event_log().len();
    let command = Command::new(
        EventId::new(),
        tx,
        actor,
        Revision::new(seq, actor),
        vec![plan.read_set],
        plan.command,
    );
    doc.commit_silent(Transaction::new(tx, actor, vec![command.clone()]))
        .unwrap();
    assert!(
        doc.commit_silent(Transaction::new(TransactionId::new(), actor, vec![command]))
            .is_err()
    );
    assert_eq!(doc.event_log().len(), events + 1);
    assert_eq!(doc.undo_manager().len(), count + 1);
    doc.undo_last().unwrap();
    assert_eq!(doc.nodes().get(id).unwrap().transform, from);
    doc.redo_via_manager().unwrap();
    assert_eq!(doc.nodes().get(id).unwrap().transform, plan.to);
    doc.policies_mut().add(Policy {
        id: "deny".into(),
        effect: Decision::Deny,
        actor: Attributes::new(),
        resource: Attributes::new(),
        actions: vec![Action::Write],
    });
    assert!(plan_move_shortcut(&doc, actor, op, id, delta).is_err());
}

#[test]
fn drag_keeps_the_pressed_document_and_versions_including_pushed_neighbors() {
    let doc = document_with_two_nodes();
    let mut tool = ToolState::new();
    let mut selection = Selection::new();
    tool.pointer_down(&doc, &mut selection, Point2D::from_f64(5., 5.), false);
    let mut retry = tool.clone();
    let end = Point2D::from_f64(55., 55.);
    let moves = tool.finish_moves(end).unwrap();
    assert_eq!(moves, retry.finish_moves(end).unwrap());
    assert_eq!(moves.len(), 2);
    assert!(tool.finish_moves(end).is_none());
    for request in &moves {
        assert_eq!(request.document_id, doc.id);
        assert_eq!(request.expected_version, doc.version_of(request.node_id));
    }
    let other = document_with_two_nodes();
    let mut seq = 0;
    assert!(matches!(
        plan_moves(
            &other,
            moves,
            doc.local_actor(),
            TransactionId::new(),
            &mut seq
        ),
        ToolOutcome::Rejected { .. }
    ));
    assert_eq!(seq, 0);
}

#[test]
fn release_at_press_never_snaps_or_pushes_neighbors() {
    let doc = document_with_two_nodes();
    let mut tool = ToolState::new();
    tool.set_snap_settings(SnapSettings {
        enabled: true,
        threshold: pg_model::Fixed::from_f64(60.),
        ..Default::default()
    });
    let at = Point2D::from_f64(5., 5.);
    tool.pointer_down(&doc, &mut Selection::new(), at, false);
    let mut returned = tool.clone();
    assert!(tool.finish_moves(at).unwrap().is_empty());
    returned.pointer_move(Point2D::from_f64(55., 55.));
    assert_eq!(
        returned.pointer_move(at),
        ToolOutcome::PreviewTransform(vec![])
    );
    assert!(returned.snap_guides().is_empty());
    assert!(returned.finish_moves(at).unwrap().is_empty());
}
