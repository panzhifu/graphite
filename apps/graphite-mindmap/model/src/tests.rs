use super::*;
use pg_model::{
    Action, ActorId, Attributes, Command, Decision, DocumentId, EdgeId, EventId, PasteParams,
    Policy, Principal, PrincipalKind, ResolvedCommand, Transaction, TransactionId, copy_graph,
    paste_commands,
};

const TOPIC: KindId = KindId::from_u128(1);

fn document() -> Document {
    let mut doc = attach(Document::new(DocumentId::from_u128(7)));
    let actor = ActorId::from_u128(1);
    doc.set_local_actor(actor);
    doc.register_principal(Principal::new(actor, PrincipalKind::User));
    doc.policies_mut().add(Policy {
        id: "edit".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write, Action::Delete],
    });
    doc
}

fn submit(doc: &mut Document, payload: ResolvedCommand) -> Result<(), Conflict> {
    let tx = TransactionId::new();
    let actor = doc.local_actor();
    let cmd = Command::new(
        EventId::new(),
        tx,
        actor,
        doc.revision_for(actor),
        vec![],
        payload,
    );
    doc.commit(Transaction::new(tx, actor, vec![cmd]))
        .map(|_| ())
}

fn topic(doc: &mut Document, x: f64, y: f64) -> NodeId {
    add_topic(doc, Transform2D::at(x, y, 100., 40.))
}

fn add_topic(doc: &mut Document, transform: Transform2D) -> NodeId {
    let id = NodeId::new();
    submit(
        doc,
        ResolvedCommand::AddNode {
            id,
            kind: TOPIC,
            parent: None,
            position: 0,
            transform,
        },
    )
    .unwrap();
    id
}

fn branch(doc: &mut Document, source: NodeId, target: NodeId) -> Result<(), Conflict> {
    submit(
        doc,
        ResolvedCommand::AddEdge {
            id: EdgeId::new(),
            kind: BRANCH,
            source,
            target,
        },
    )
}

#[test]
fn links_and_branches_have_independent_semantics() {
    let mut doc = document();
    let a = topic(&mut doc, 0., 0.);
    let b = topic(&mut doc, 160., 0.);
    let c = topic(&mut doc, 320., 0.);
    branch(&mut doc, a, b).unwrap();
    branch(&mut doc, b, c).unwrap();
    assert!(branch(&mut doc, c, a).is_err());
    assert!(branch(&mut doc, a, c).is_err());
    assert!(branch(&mut doc, a, a).is_err());
    submit(
        &mut doc,
        ResolvedCommand::AddEdge {
            id: EdgeId::new(),
            kind: TOPIC,
            source: c,
            target: a,
        },
    )
    .unwrap();
    assert_eq!(parent(&doc, a), None);
    assert_eq!(parent(&doc, c), Some(b));
    assert_eq!(doc.nodes().get(c).unwrap().parent, None);
}

#[test]
fn navigation_follows_visual_order_and_stops_at_ends() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let last = topic(&mut doc, 160., 80.);
    let first = topic(&mut doc, 160., 0.);
    branch(&mut doc, root, last).unwrap();
    branch(&mut doc, root, first).unwrap();
    assert_eq!(navigate(&doc, root, Direction::Right), Some(first));
    assert_eq!(navigate(&doc, first, Direction::Down), Some(last));
    assert_eq!(navigate(&doc, last, Direction::Up), Some(first));
    assert_eq!(navigate(&doc, last, Direction::Left), Some(root));
    assert_eq!(navigate(&doc, first, Direction::Up), None);
    assert_eq!(navigate(&doc, last, Direction::Down), None);
}

#[test]
fn folding_follows_branch_edges_and_not_group_membership() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let group = topic(&mut doc, 160., 0.);
    let grouped = NodeId::new();
    submit(
        &mut doc,
        ResolvedCommand::AddNode {
            id: grouped,
            kind: TOPIC,
            parent: Some(group),
            position: 0,
            transform: Transform2D::at(0., 0., 100., 40.),
        },
    )
    .unwrap();
    update_snapshot(&mut doc, |s| {
        s.nodes.get_mut(group).unwrap().kind = pg_model::GROUP_KIND
    });
    branch(&mut doc, root, group).unwrap();
    submit(
        &mut doc,
        ResolvedCommand::SetNodeFlag {
            id: root,
            flag: BRANCH_COLLAPSED.bits(),
            enabled: true,
        },
    )
    .unwrap();
    assert!(!doc.is_node_visible(group));
    assert!(doc.is_node_visible(grouped));
    assert_eq!(doc.nodes().get(grouped).unwrap().parent, Some(group));
    assert_eq!(doc.nodes().get(root).unwrap().flags, BRANCH_COLLAPSED);
}

#[test]
fn moving_and_arranging_a_folded_branch_include_its_descendants() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let child = topic(&mut doc, 300., 200.);
    let leaf = topic(&mut doc, 800., 400.);
    branch(&mut doc, root, child).unwrap();
    branch(&mut doc, child, leaf).unwrap();
    let open = layout_right(&doc, root, doc.spatial()).unwrap();
    let delta = pg_model::Vector2D::from_f64(25., 30.);
    let subtree = SubtreeMove::new(&doc, root, doc.spatial()).unwrap();
    let translated = subtree.translated(delta);
    submit(
        &mut doc,
        ResolvedCommand::SetNodeFlag {
            id: root,
            flag: BRANCH_COLLAPSED.bits(),
            enabled: true,
        },
    )
    .unwrap();
    assert!(!subtree.is_current(&doc));
    let moved = SubtreeMove::new(&doc, root, doc.spatial())
        .unwrap()
        .translated(delta);
    assert_eq!(moved, translated);
    assert!(SubtreeMove::new(&doc, child, doc.spatial()).is_none());
    assert_eq!(layout_right(&doc, root, doc.spatial()).unwrap(), open);
    assert!(layout_right(&doc, child, doc.spatial()).is_none());
}

#[test]
fn right_growth_accounts_for_subtrees_and_neighbouring_branches() {
    let mut doc = document();
    let root = topic(&mut doc, -160., -20.);
    let size = Size2D::from_f64(100., 80.);
    assert_eq!(
        child_position(&doc, root, size),
        Some(Point2D::from_f64(0., -40.))
    );
    let first = topic(&mut doc, 0., -20.);
    let leaf = topic(&mut doc, 160., 68.);
    branch(&mut doc, root, first).unwrap();
    branch(&mut doc, first, leaf).unwrap();
    assert_eq!(
        child_position(&doc, root, size),
        Some(Point2D::from_f64(0., 132.))
    );
    let second = topic(&mut doc, 0., 132.);
    branch(&mut doc, root, second).unwrap();
    let cousin = topic(&mut doc, 160., 132.);
    branch(&mut doc, second, cousin).unwrap();
    assert_eq!(
        child_position(&doc, first, size),
        Some(Point2D::from_f64(160., 196.))
    );
}

#[test]
fn layout_from_a_leaf_packs_whole_subtrees_in_visual_order() {
    let mut doc = document();
    let root = topic(&mut doc, -200., 30.);
    // The lower topic starts higher but its centre is below the upper one.
    let lower = add_topic(&mut doc, Transform2D::at(-400., -20., 70., 220.));
    let upper = add_topic(&mut doc, Transform2D::at(900., 20., 250., 20.));
    let last = add_topic(&mut doc, Transform2D::at(0., 200., 85., 80.));
    let first = add_topic(&mut doc, Transform2D::at(0., -50., 60., 120.));
    let cousin = topic(&mut doc, 20., -300.);
    let other = topic(&mut doc, 800., 700.);
    let outside = topic(&mut doc, 0., 0.);
    for (from, to) in [
        (root, lower),
        (root, upper),
        (upper, last),
        (upper, first),
        (lower, cousin),
        (other, outside),
    ] {
        branch(&mut doc, from, to).unwrap();
    }
    submit(
        &mut doc,
        ResolvedCommand::AddEdge {
            id: EdgeId::new(),
            kind: TOPIC,
            source: outside,
            target: last,
        },
    )
    .unwrap();
    let edges = doc.edges().clone();
    let plan = layout_right(&doc, last, doc.spatial()).unwrap();
    assert_eq!(layout_right(&doc, root, doc.spatial()).unwrap(), plan);
    assert_eq!(plan.len(), 5);
    for cmd in plan {
        let ResolvedCommand::SetTransform { id, transform } = cmd else {
            panic!()
        };
        assert!([upper, lower, first, last, cousin].contains(&id));
        assert_eq!(transform.size, doc.nodes().get(id).unwrap().transform.size);
        doc.preview_transform(id, transform);
    }
    let rect = |id| doc.spatial().bounds_of(id).unwrap().rect;
    assert_eq!(rect(root).origin, Point2D::from_f64(-200., 30.));
    assert_eq!(rect(upper).origin.x, Fixed::from_f64(-40.));
    assert_eq!(rect(lower).origin.x, rect(upper).origin.x);
    assert_eq!(rect(first).origin.x, Fixed::from_f64(270.));
    assert_eq!(rect(last).origin.x, rect(first).origin.x);
    assert_eq!(rect(cousin).origin.x, Fixed::from_f64(90.));
    assert_eq!(rect(first).max().y + VERTICAL_GAP, rect(last).min().y);
    let top = rect(upper).union(rect(first)).union(rect(last));
    let bottom = rect(lower).union(rect(cousin));
    assert_eq!(top.max().y + VERTICAL_GAP, bottom.min().y);
    assert_eq!(top.center().y, rect(upper).center().y);
    assert_eq!(bottom.center().y, rect(cousin).center().y);
    assert_eq!(top.union(bottom).center().y, rect(root).center().y);
    assert_eq!(rect(other).origin, Point2D::from_f64(800., 700.));
    assert_eq!(rect(outside).origin, Point2D::ORIGIN);
    assert_eq!(doc.edges(), &edges);
    assert!(layout_right(&doc, upper, doc.spatial()).unwrap().is_empty());
}

#[test]
fn layout_breaks_vertical_ties_by_id_and_respects_rotated_bounds() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let rotated = Transform2D {
        rotation: Fixed::from_f64(std::f64::consts::FRAC_PI_2),
        ..Transform2D::at(10., 25., 120., 60.)
    };
    let a = add_topic(&mut doc, rotated);
    let b = add_topic(&mut doc, rotated);
    branch(&mut doc, root, a.max(b)).unwrap();
    branch(&mut doc, root, a.min(b)).unwrap();
    for cmd in layout_right(&doc, root, doc.spatial()).unwrap() {
        let ResolvedCommand::SetTransform { id, transform } = cmd else {
            panic!()
        };
        assert_eq!(transform.rotation, rotated.rotation);
        doc.preview_transform(id, transform);
    }
    let top = doc.spatial().bounds_of(a.min(b)).unwrap().rect;
    let bottom = doc.spatial().bounds_of(a.max(b)).unwrap().rect;
    assert_eq!(top.min().x, Fixed::from_f64(160.));
    assert_eq!(top.max().y + VERTICAL_GAP, bottom.min().y);
    assert!(layout_right(&doc, b, doc.spatial()).unwrap().is_empty());
}

#[test]
fn layout_refuses_unsafe_nodes_anywhere_in_the_selected_tree() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    assert!(layout_right(&doc, root, doc.spatial()).is_none());
    let current = topic(&mut doc, 0., 0.);
    let sibling = topic(&mut doc, 0., 50.);
    branch(&mut doc, root, current).unwrap();
    branch(&mut doc, root, sibling).unwrap();
    for (id, flag) in [
        (root, NodeFlags::LOCKED),
        (sibling, NodeFlags::LOCKED),
        (sibling, NodeFlags::HIDDEN),
    ] {
        let mut unsafe_doc = doc.clone();
        flag_node(&mut unsafe_doc, id, flag);
        assert!(layout_right(&unsafe_doc, current, unsafe_doc.spatial()).is_none());
    }
    let mut grouped = doc.clone();
    submit(
        &mut grouped,
        ResolvedCommand::SetParent {
            id: sibling,
            parent: Some(current),
            position: 0,
        },
    )
    .unwrap();
    assert!(layout_right(&grouped, root, grouped.spatial()).is_none());
    let mut empty = doc.clone();
    let mut invalid = doc.nodes().get(sibling).unwrap().transform;
    invalid.size = Size2D::ZERO;
    empty.preview_transform(sibling, invalid);
    assert!(layout_right(&empty, current, empty.spatial()).is_none());
    assert!(layout_right(&empty, current, doc.spatial()).is_none());
}

#[test]
fn layout_refuses_clipped_bounds_and_out_of_range_positions() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let current = topic(&mut doc, 0., 0.);
    branch(&mut doc, root, current).unwrap();
    let mut clipped = doc.clone();
    let mut rotated = Transform2D::at(0., 0., 120., 200.);
    rotated.rotation = Fixed::from_f64(std::f64::consts::FRAC_PI_2);
    rotated.position.x = Fixed::MIN;
    clipped.preview_transform(current, rotated);
    assert!(layout_right(&clipped, current, clipped.spatial()).is_none());
    let mut near_limit = doc.nodes().get(root).unwrap().transform;
    near_limit.position.x = Fixed::MAX - near_limit.size.width;
    doc.preview_transform(root, near_limit);
    assert!(layout_right(&doc, current, doc.spatial()).is_none());
}

#[test]
fn layout_rejects_corrupt_imports_even_off_the_selected_path() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let current = topic(&mut doc, 0., 0.);
    let sibling = topic(&mut doc, 0., 50.);
    branch(&mut doc, root, current).unwrap();
    branch(&mut doc, root, sibling).unwrap();
    let edge = doc.edges().iter().next().unwrap().1.clone();
    for (source, target) in [
        (current, root),
        (sibling, sibling),
        (root, sibling),
        (current, sibling),
        (sibling, NodeId::new()),
        (NodeId::new(), root),
    ] {
        let mut imported = doc.clone();
        update_snapshot(&mut imported, |s| {
            s.edges.insert(
                EdgeId::new(),
                pg_model::Edge {
                    source,
                    target,
                    ..edge.clone()
                },
            );
        });
        assert!(layout_right(&imported, current, imported.spatial()).is_none());
    }
}

#[test]
fn subtree_move_rejects_unsafe_members_but_ignores_stationary_siblings() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let selected = topic(&mut doc, 160., 0.);
    let leaf = topic(&mut doc, 320., 0.);
    let sibling = topic(&mut doc, 160., 100.);
    let outside = topic(&mut doc, 480., 0.);
    branch(&mut doc, root, selected).unwrap();
    branch(&mut doc, root, sibling).unwrap();
    branch(&mut doc, selected, leaf).unwrap();
    let plan = |doc: &Document, id| SubtreeMove::new(doc, id, doc.spatial());
    assert!(plan(&doc, outside).is_none());
    let delta = pg_model::Vector2D::from_f64(-9.25, 3.5);
    assert_eq!(plan(&doc, leaf).unwrap().translated(delta).len(), 1);
    assert_eq!(plan(&doc, root).unwrap().translated(delta).len(), 4);
    flag_node(&mut doc, sibling, NodeFlags::LOCKED);
    assert!(plan(&doc, root).is_none());
    assert_eq!(plan(&doc, selected).unwrap().translated(delta).len(), 2);
    for id in [selected, leaf] {
        for flag in [NodeFlags::LOCKED, NodeFlags::HIDDEN] {
            let mut invalid = doc.clone();
            flag_node(&mut invalid, id, flag);
            assert!(plan(&invalid, selected).is_none());
        }
        let mut group = doc.clone();
        update_snapshot(&mut group, |s| {
            s.nodes.get_mut(id).unwrap().kind = pg_model::GROUP_KIND
        });
        assert!(plan(&group, selected).is_none());
        for (child, parent) in [(outside, id), (id, outside)] {
            let mut grouped = doc.clone();
            submit(
                &mut grouped,
                ResolvedCommand::SetParent {
                    id: child,
                    parent: Some(parent),
                    position: 0,
                },
            )
            .unwrap();
            assert!(plan(&grouped, selected).is_none());
        }
    }
}

#[test]
fn subtree_move_refuses_corrupt_ancestry_and_descendant_branches() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let selected = topic(&mut doc, 160., 0.);
    let leaf = topic(&mut doc, 320., 0.);
    let other = topic(&mut doc, 320., 100.);
    branch(&mut doc, root, selected).unwrap();
    branch(&mut doc, selected, leaf).unwrap();
    let edge = doc.edges().iter().next().unwrap().1.clone();
    for (source, target) in [
        (other, selected),
        (other, leaf),
        (selected, leaf),
        (leaf, root),
        (leaf, selected),
        (leaf, leaf),
        (leaf, NodeId::new()),
        (NodeId::new(), root),
    ] {
        let mut imported = doc.clone();
        update_snapshot(&mut imported, |s| {
            s.edges.insert(
                EdgeId::new(),
                pg_model::Edge {
                    source,
                    target,
                    ..edge.clone()
                },
            );
        });
        assert!(SubtreeMove::new(&imported, selected, imported.spatial()).is_none());
    }
    update_snapshot(&mut doc, |s| {
        s.edges.insert(
            EdgeId::new(),
            pg_model::Edge {
                source: leaf,
                target: other,
                flags: EdgeFlags::HIDDEN,
                ..edge
            },
        );
    });
    assert!(SubtreeMove::new(&doc, selected, doc.spatial()).is_none());
}

#[test]
fn subtree_move_checks_the_entire_measured_footprint_before_translation() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let mut last = Transform2D::at(0., 0., 80., 40.);
    last.position.x = Fixed::MAX - Fixed::from_f64(120.);
    let leaf = add_topic(&mut doc, last);
    branch(&mut doc, root, leaf).unwrap();
    let mut layout = doc.clone();
    let mut measured = last;
    measured.size.width = Fixed::from_f64(110.);
    layout.preview_transform(leaf, measured);
    let plan = SubtreeMove::new(&doc, root, layout.spatial()).unwrap();
    assert!(plan.translated(pg_model::Vector2D::ZERO).is_empty());
    assert!(
        plan.translated(pg_model::Vector2D::from_f64(11., 0.))
            .is_empty()
    );
    let delta = pg_model::Vector2D::from_f64(10., -3.);
    let translated = plan.translated(delta);
    assert_eq!(translated.len(), 2);
    assert!(translated.contains(&(
        leaf,
        Transform2D {
            position: last.position + delta,
            ..last
        }
    )));
    let smaller = SubtreeMove::new(&layout, root, doc.spatial()).unwrap();
    assert!(
        smaller
            .translated(pg_model::Vector2D::from_f64(11., 0.))
            .is_empty()
    );
    measured.size = Size2D::ZERO;
    layout.preview_transform(leaf, measured);
    assert!(SubtreeMove::new(&doc, root, layout.spatial()).is_none());
}

#[test]
fn branch_survives_sync_save_and_clipboard_history() {
    let mut doc = document();
    let a = topic(&mut doc, 0., 0.);
    let b = topic(&mut doc, 160., 0.);
    branch(&mut doc, a, b).unwrap();
    let mut peer = document();
    peer.set_local_actor(ActorId::from_u128(2));
    peer.apply_changes(&doc.changes_since(None)).unwrap();
    assert_eq!(parent(&peer, b), Some(a));
    let mut restored = attach(Document::from_binary(&doc.to_binary().unwrap()).unwrap());
    restored.set_local_actor(doc.local_actor());
    assert_eq!(parent(&restored, b), Some(a));
    let params = PasteParams {
        actor: restored.local_actor(),
        transaction: TransactionId::new(),
        target_center: Point2D::from_f64(800., 500.),
    };
    let mut seq = restored.lamport();
    let plan = paste_commands(
        &copy_graph(&restored, &[a, b]).unwrap(),
        &restored,
        &params,
        &mut seq,
    )
    .unwrap();
    restored
        .commit(Transaction::new(
            params.transaction,
            params.actor,
            plan.commands,
        ))
        .unwrap();
    let pasted = plan
        .new_node_ids
        .iter()
        .find_map(|id| parent(&restored, *id).map(|source| (source, *id)))
        .unwrap();
    assert!(plan.new_node_ids.contains(&pasted.0));
    restored.undo_last().unwrap();
    assert_eq!(parent(&restored, pasted.1), None);
    restored.redo_via_manager().unwrap();
    assert_eq!(parent(&restored, pasted.1), Some(pasted.0));
}

fn update_snapshot(doc: &mut Document, edit: impl FnOnce(&mut pg_model::DocumentSnapshot)) {
    let actor = doc.local_actor();
    let mut snapshot = doc.snapshot();
    edit(&mut snapshot);
    *doc = attach(snapshot.into_document().unwrap());
    doc.set_local_actor(actor);
}

fn flag_node(doc: &mut Document, id: NodeId, flag: NodeFlags) {
    submit(
        doc,
        ResolvedCommand::SetNodeFlag {
            id,
            flag: flag.bits(),
            enabled: true,
        },
    )
    .unwrap();
}

#[test]
fn concurrent_cyclic_branch_is_recorded_without_corrupting_the_tree() {
    let mut a = document();
    let root = topic(&mut a, 10., 0.);
    let child = topic(&mut a, 20., 0.);
    let mut b = document();
    let other = ActorId::from_u128(2);
    b.register_principal(Principal::new(other, PrincipalKind::User));
    b.set_local_actor(other);
    b.apply_changes(&a.changes_since(None)).unwrap();
    let cursor = pg_model::SyncCursor::new(pg_model::Revision::new(a.lamport(), a.local_actor()));
    branch(&mut a, root, child).unwrap();
    branch(&mut b, child, root).unwrap();
    let changes = b.changes_since(Some(cursor));
    assert_eq!(a.apply_changes(&changes).unwrap(), 1);
    assert_eq!(a.edges().iter().count(), 1);
    assert_eq!(parent(&a, child), Some(root));
    assert!(
        a.oplog()
            .contains(pg_model::OpId::from_revision(pg_model::Revision::new(
                b.lamport(),
                other
            )))
    );
    assert_eq!(a.event_log().entries().len(), 4);
    assert_eq!(a.apply_changes(&changes).unwrap(), 0);
}

#[test]
fn subtree_move_requires_a_single_hit_and_a_current_document() {
    use pg_interaction::{Selection, ToolKind, ToolOutcome};
    let mut doc = document();
    let root = add_topic(&mut doc, Transform2D::at(0., 0., 10., 10.));
    let child = add_topic(&mut doc, Transform2D::at(50., 50., 10., 10.));
    let actor = ActorId::from_u128(1);
    let connect = |doc: &mut Document, kind| {
        let tx = TransactionId::new();
        let command = Command::new(
            EventId::new(),
            tx,
            actor,
            doc.revision_for(actor),
            vec![],
            ResolvedCommand::AddEdge {
                id: pg_model::EdgeId::new(),
                kind,
                source: root,
                target: child,
            },
        );
        doc.commit(pg_model::Transaction::new(tx, actor, vec![command]))
            .unwrap();
    };
    connect(&mut doc, BRANCH);
    let mut selection = Selection::new();
    let mut tool = MindmapTool::default();
    let start = Point2D::from_f64(5., 5.);
    let end = Point2D::from_f64(55., 5.);
    assert!(!tool.begin_subtree_move(&doc, &doc, &selection, start));
    selection.select(root);
    assert!(!tool.begin_subtree_move(&doc, &doc, &selection, end));
    selection.add(child);
    assert!(!tool.begin_subtree_move(&doc, &doc, &selection, start));
    selection.select(root);
    tool.set_tool(ToolKind::Hand);
    assert!(!tool.begin_subtree_move(&doc, &doc, &selection, start));
    tool.set_tool(ToolKind::Select);
    assert!(tool.begin_subtree_move(&doc, &doc, &selection, start));
    assert!(tool.is_moving_subtree());
    tool.pointer_move(end);
    assert_eq!(
        tool.pointer_move(start),
        ToolOutcome::PreviewTransform(vec![])
    );
    let mut sequence = doc.lamport();
    let initial = sequence;
    assert_eq!(
        tool.pointer_up(
            &doc,
            &mut selection,
            start,
            actor,
            TransactionId::new(),
            &mut sequence
        ),
        ToolOutcome::None
    );
    let layout = doc.clone();
    assert!(tool.begin_subtree_move(&doc, &layout, &selection, start));
    tool.pointer_move(end);
    connect(&mut doc, KindId::from_u128(1));
    assert_eq!(
        tool.pointer_up(
            &doc,
            &mut selection,
            end,
            actor,
            TransactionId::new(),
            &mut sequence
        ),
        ToolOutcome::None
    );
    assert!(!tool.begin_subtree_move(&doc, &layout, &selection, start));
    assert!(!tool.is_dragging());
    assert_eq!(selection.to_vec(), [root]);
    assert_eq!(sequence, initial);
}

mod contracts;
