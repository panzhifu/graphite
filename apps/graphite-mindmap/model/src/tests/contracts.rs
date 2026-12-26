use super::*;
use pg_model::{Connection, Endpoint, Port, PortDirection};

#[test]
fn batch_rejects_second_parent_without_committing_the_first_edge() {
    let mut doc = document();
    let first = topic(&mut doc, 0., 0.);
    let second = topic(&mut doc, 0., 100.);
    let target = topic(&mut doc, 160., 0.);
    let tx = TransactionId::new();
    let actor = doc.local_actor();
    let commands = [first, second]
        .into_iter()
        .map(|source| {
            Command::new(
                EventId::new(),
                tx,
                actor,
                doc.revision_for(actor),
                vec![],
                ResolvedCommand::AddEdge {
                    id: EdgeId::new(),
                    kind: BRANCH,
                    source,
                    target,
                },
            )
        })
        .collect();
    let before = doc.clone();
    assert!(doc.commit(Transaction::new(tx, actor, commands)).is_err());
    assert_eq!(doc, before);
}

#[test]
fn branches_reject_ports_and_ordinary_links_keep_them() {
    let mut doc = document();
    let source = topic(&mut doc, 0., 0.);
    let target = topic(&mut doc, 160., 0.);
    for (id, port, direction) in [
        (source, "out", PortDirection::Output),
        (target, "in", PortDirection::Input),
    ] {
        submit(
            &mut doc,
            ResolvedCommand::set_ports(id, vec![Port::new(port, direction, "number")]),
        )
        .unwrap();
    }
    let connection = Connection {
        source: Endpoint::new(source, "out"),
        target: Endpoint::new(target, "in"),
    };
    let connect = |kind| ResolvedCommand::ConnectPorts {
        id: EdgeId::new(),
        kind,
        connection: connection.clone(),
    };
    assert_eq!(submit(&mut doc, connect(BRANCH)), Err(no_ports()));
    let id = EdgeId::new();
    submit(
        &mut doc,
        ResolvedCommand::AddEdge {
            id,
            kind: BRANCH,
            source,
            target,
        },
    )
    .unwrap();
    assert_eq!(
        submit(
            &mut doc,
            ResolvedCommand::ReconnectPorts {
                id,
                connection: connection.clone()
            }
        ),
        Err(no_ports())
    );
    submit(&mut doc, connect(TOPIC)).unwrap();
    assert!(doc.edges().get(id).unwrap().port_pair().is_none());
    assert_eq!(parent(&doc, target), Some(source));
}

#[test]
fn visibility_is_local_to_the_host_and_updates_on_sync_and_history() {
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let child = topic(&mut doc, 160., 0.);
    branch(&mut doc, root, child).unwrap();
    let mut peer = document();
    peer.set_local_actor(ActorId::from_u128(2));
    peer.apply_changes(&doc.changes_since(None)).unwrap();
    assert!(peer.is_node_visible(child));
    flag_node(&mut doc, root, BRANCH_COLLAPSED);
    assert_eq!(peer.apply_changes(&doc.changes_since(None)).unwrap(), 1);
    assert!(!peer.is_node_visible(child));
    let bytes = doc.to_binary().unwrap();
    let plain = Document::from_binary(&bytes).unwrap();
    assert!(plain.is_node_visible(child));
    let attached = attach(plain.clone());
    assert!(!attached.is_node_visible(child));
    assert!(plain.is_node_visible(child));
    assert_eq!(attached.to_binary().unwrap(), bytes);
    doc.undo_last().unwrap();
    assert!(doc.is_node_visible(child));
    doc.redo_via_manager().unwrap();
    assert!(!doc.is_node_visible(child));
}

#[test]
fn cancelled_stale_or_denied_drag_cannot_submit_partial_moves() {
    use pg_interaction::{Selection, ToolOutcome};
    let mut doc = document();
    let root = topic(&mut doc, 0., 0.);
    let child = topic(&mut doc, 160., 0.);
    branch(&mut doc, root, child).unwrap();
    let mut tool = MindmapTool::default();
    let mut selection = Selection::new();
    let start = Point2D::from_f64(10., 10.);
    let end = Point2D::from_f64(50., 10.);
    let mut sequence = doc.lamport();
    for step in 0..3 {
        selection.select(root);
        assert!(tool.begin_subtree_move(&doc, &doc, &selection, start));
        assert!(
            matches!(tool.pointer_move(end), ToolOutcome::PreviewTransform(moves) if moves.len() == 2)
        );
        let actor = match step {
            0 => {
                tool.cancel();
                doc.local_actor()
            }
            1 => {
                selection.select(child);
                doc.local_actor()
            }
            _ => ActorId::from_u128(999),
        };
        let outcome = tool.pointer_up(
            &doc,
            &mut selection,
            end,
            actor,
            TransactionId::new(),
            &mut sequence,
        );
        if step == 2 {
            assert!(matches!(outcome, ToolOutcome::Rejected { .. }));
        } else {
            assert_eq!(outcome, ToolOutcome::None);
        }
        assert_eq!(sequence, doc.lamport());
        assert!(!tool.is_dragging());
    }
}
