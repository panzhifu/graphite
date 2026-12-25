use super::test_state;
use crate::{app_state::AppState, canvas_view::canvas_layout};
use pg_interaction::wires::{STYLE, WireLayout};
use pg_model::{
    AttrValue, AttributeTarget, Connection, Document, EdgeId, Endpoint, NodeId, Point2D as P, Port,
    PortDirection as Dir, ResolvedCommand as Cmd,
};

fn default_ports() -> Vec<Port> {
    let mut ports = pg_model::ports::four_sided_ports("*", "*").to_vec();
    ports.extend([
        Port::new("out_left", Dir::Output, "*").on(pg_model::PortSide::Left),
        Port::new("in_right", Dir::Input, "*").on(pg_model::PortSide::Right),
        Port::new("out_top", Dir::Output, "*").on(pg_model::PortSide::Top),
        Port::new("in_bottom", Dir::Input, "*").on(pg_model::PortSide::Bottom),
    ]);
    ports
}

fn setup() -> (AppState, [NodeId; 3]) {
    let mut state = test_state();
    state.create_project("wire test").unwrap();
    let ids = [(0., 0.), (300., 0.), (150., 100.)].map(|(x, y)| {
        state.create_node(
            crate::node_registry::IMAGE_ID,
            pg_model::Transform2D::at(x, y, 80., 50.),
            None,
        );
        let id = state
            .engine
            .spatial()
            .query_point(P::from_f64(x + 1., y + 1.))[0];
        state.submit_payload(Cmd::set_ports(id, default_ports()));
        id
    });
    (state, ids)
}

fn layout(s: &AppState) -> (Document, WireLayout) {
    let doc = canvas_layout(s, |_, _| (0., 18.));
    let wires = WireLayout::new(&doc, s.camera.scale);
    (doc, wires)
}

fn drag(s: &mut AppState, from: &Endpoint, to: &Endpoint) -> bool {
    let (doc, w) = layout(s);
    let Some(&at) = w.ports.get(from) else {
        return false;
    };
    assert!(s.wire_press(&doc, &w, at, false, false));
    let at = w.ports[to] + pg_model::Vector2D::from_f64(3., 1.);
    s.wiring.update(&s.engine, &w, at);
    let preview = s.wiring.preview(&w);
    assert_eq!(preview.candidate.as_ref(), Some(to));
    let cmds = s.wiring.release(&s.engine, &w, at);
    assert_eq!(!cmds.is_empty(), preview.valid);
    s.submit_wires(cmds);
    preview.valid
}

fn only(s: &AppState) -> EdgeId {
    assert_eq!(s.engine.edges().len(), 1);
    EdgeId::from_u128(*s.engine.edges().iter().next().unwrap().0)
}

fn wire(s: &AppState, id: EdgeId) -> Connection {
    s.engine.edges().get(id).unwrap().connection().unwrap()
}

#[test]
fn snap_reverse_reconnect_invalid_drop_cancel_delete_and_history() {
    let (mut s, [a, b, c]) = setup();
    let pin = Endpoint::new;
    let (ao, bi, ci, co) = (pin(a, "out"), pin(b, "in"), pin(c, "in"), pin(c, "out"));
    assert!(drag(&mut s, &bi, &ao));
    let id = only(&s);
    let original = wire(&s, id);
    assert_eq!(original.source, ao);
    assert_eq!(original.target, bi);
    assert!(!drag(&mut s, &ao, &bi));
    assert!(!drag(&mut s, &co, &bi));
    assert!(!drag(&mut s, &ao, &co));
    assert!(!drag(&mut s, &ao, &pin(a, "in")));
    assert_eq!(wire(&s, id), original);
    let (doc, w) = layout(&s);
    assert!(s.wire_press(&doc, &w, w.ports[&bi], false, false));
    s.wiring.update(&s.engine, &w, w.ports[&ci]);
    s.cancel_drag();
    assert_eq!(wire(&s, id), original);
    assert!(drag(&mut s, &bi, &ci));
    assert_eq!(wire(&s, id).target, ci);
    assert!(s.undo());
    assert_eq!(wire(&s, id), original);
    assert!(s.redo());
    assert_eq!(wire(&s, id).target, ci);
    let (doc, w) = layout(&s);
    let path = &w.paths[&id];
    assert!(s.wire_press(&doc, &w, path[path.len() / 2], false, false));
    assert_eq!(s.wiring.selected, Some(id));
    assert!(drag(&mut s, &ao, &pin(b, "out")));
    assert_eq!(wire(&s, id).source, pin(b, "out"));
    s.run_action(pg_interaction::action_names::DELETE);
    assert!(s.engine.edges().is_empty());
    assert!(s.undo());
    assert_eq!(only(&s), id);
}

#[test]
fn split_and_multi_cut_are_atomic() {
    let (mut s, [a, b, c]) = setup();
    assert!(drag(
        &mut s,
        &Endpoint::new(a, "out"),
        &Endpoint::new(b, "in")
    ));
    let id = only(&s);
    let (doc, w) = layout(&s);
    s.selection.select(c);
    assert!(s.wire_press(
        &doc,
        &w,
        P::new(
            pg_model::Fixed::from_f64(170.),
            w.ports[&Endpoint::new(a, "out")].y
        ),
        false,
        true
    ));
    assert_eq!(s.engine.edges().len(), 2);
    assert_eq!(wire(&s, id).target.node, c);
    assert!(s.undo());
    assert_eq!(only(&s), id);
    assert!(s.redo());
    let (doc, w) = layout(&s);
    assert!(s.wire_press(&doc, &w, P::from_f64(-20., 70.), true, false));
    let commands = s.wiring.release(&doc, &w, P::from_f64(400., 70.));
    assert_eq!(commands.len(), 2);
    s.submit_wires(commands);
    assert!(s.engine.edges().is_empty());
    assert!(s.undo());
    assert_eq!(s.engine.edges().len(), 2);
}

#[test]
fn typed_ports_and_presentation_survive_copy_and_project_reload() {
    let (mut s, [a, b, _]) = setup();
    let mut port = Port::new("result", Dir::Output, "text");
    port.color = Some([45, 145, 243]);
    s.submit_payload(Cmd::set_ports(a, vec![port.clone()]));
    s.submit_payload(Cmd::set_ports(
        b,
        vec![Port::new("prompt", Dir::Input, "image")],
    ));
    let from = Endpoint::new(a, "result");
    let to = Endpoint::new(b, "prompt");
    assert!(!drag(&mut s, &from, &to));
    s.submit_payload(Cmd::set_ports(
        b,
        vec![Port::new("prompt", Dir::Input, "text")],
    ));
    assert!(drag(&mut s, &from, &to));
    let id = only(&s);
    let before = s.engine.document().clone();
    s.submit_payload(Cmd::set_ports(a, vec![]));
    assert_eq!(s.engine.document(), &before);
    port.label = "结果".into();
    s.submit_payload(Cmd::set_ports(a, vec![port.clone()]));
    for (key, value) in [("label", "传递文本"), (STYLE, "orthogonal")] {
        s.submit_payload(Cmd::SetAttribute {
            target: AttributeTarget::Edge(id),
            key: key.into(),
            value: AttrValue::Str(value.into()),
        });
    }
    s.selection.set(vec![a, b]);
    let payload = s.copy_selection().unwrap();
    s.paste_payload(&payload).unwrap();
    assert_eq!(s.engine.edges().len(), 2);
    let project = s.project_id.unwrap();
    s.save();
    assert!(!s.dirty);
    s.open_project(project).unwrap();
    assert_eq!(s.engine.edges().len(), 2);
    assert_eq!(s.engine.port(&from), Some(&port));
    for (key, e) in s.engine.edges().iter() {
        let c = e.connection().unwrap();
        assert_eq!(c.source.port, "result");
        assert_eq!(c.target.port, "prompt");
        assert_eq!(
            e.attributes.get("label").unwrap().as_str(),
            Some("传递文本")
        );
        assert_eq!(
            e.attributes.get(STYLE).unwrap().as_str(),
            Some("orthogonal")
        );
        if *key != id.get().as_u128() {
            assert_ne!(c.source.node, a);
            assert_ne!(c.target.node, b);
        }
        assert!(
            s.engine
                .validate_connection(&c, Some(EdgeId::from_u128(*key)))
                .is_ok()
        );
    }
}

#[test]
fn invalid_second_connection_cannot_leave_partial_graph() {
    let (mut s, [a, b, c]) = setup();
    let before = s.engine.document().clone();
    let commands = [a, c].map(|source| Cmd::ConnectPorts {
        id: EdgeId::new(),
        kind: crate::node_registry::IMAGE_ID,
        connection: Connection {
            source: Endpoint::new(source, "out"),
            target: Endpoint::new(b, "in"),
        },
    });
    s.submit_wires(commands.to_vec());
    assert_eq!(s.engine.document(), &before);
}

#[test]
fn line_styles_share_pick_geometry_and_orthogonal_avoids_middle_node() {
    let (mut s, [a, b, c]) = setup();
    assert!(drag(
        &mut s,
        &Endpoint::new(a, "out"),
        &Endpoint::new(b, "in")
    ));
    let id = only(&s);
    s.submit_payload(Cmd::SetTransform {
        id: c,
        transform: pg_model::Transform2D::at(150., 0., 80., 50.),
    });
    for style in ["straight", "orthogonal", "curve"] {
        s.submit_payload(Cmd::SetAttribute {
            target: AttributeTarget::Edge(id),
            key: STYLE.into(),
            value: AttrValue::Str(style.into()),
        });
        let (doc, w) = layout(&s);
        let path = &w.paths[&id];
        for pair in path.windows(2) {
            let line = pg_model::Rect::from_min_max(pair[0].min(pair[1]), pair[0].max(pair[1]));
            assert_eq!(w.edge_at(line.center()), Some(id));
            if style == "orthogonal" {
                assert!(!line.intersects(doc.spatial().bounds_of(c).unwrap().rect));
                assert!(line.size.width.is_zero() || line.size.height.is_zero());
            }
        }
    }
}

#[test]
fn multiple_outputs_dynamic_inputs_and_cascade_undo() {
    let (mut s, [a, b, c]) = setup();
    let output = Endpoint::new(a, "out");
    assert!(drag(&mut s, &output, &Endpoint::new(b, "in")));
    assert!(drag(&mut s, &output, &Endpoint::new(c, "in")));
    let mut ports = s.engine.nodes().get(a).unwrap().ports().to_vec();
    ports[1].multiple = false;
    let before = s.engine.document().clone();
    s.submit_payload(Cmd::set_ports(a, ports));
    assert_eq!(s.engine.document(), &before);
    let duplicate = Port::new("x", Dir::Input, "*");
    s.submit_payload(Cmd::set_ports(a, vec![duplicate.clone(), duplicate]));
    assert_eq!(s.engine.document(), &before);
    s.submit_payload(Cmd::RemoveNode { id: a });
    assert!(s.engine.edges().is_empty());
    assert!(s.undo());
    assert_eq!(s.engine.edges(), before.edges());
}

#[test]
fn custom_node_creation_and_plain_edge_coexist() {
    let (mut s, [a, b, _]) = setup();
    s.paste_plain_text("Graphite");
    let id = s.selection.anchor().unwrap();
    let node = s.engine.nodes().get(id).unwrap();
    assert_eq!(node.kind, pg_model::SIMPLE_NOTE_KIND);
    assert_eq!(
        node.attributes.get("note.title"),
        Some(&pg_model::AttrValue::Str("Graphite".into()))
    );
    assert!(node.attributes.get(pg_model::BLOCKS_KEY).is_none());
    assert!(s.undo());
    assert!(!s.engine.nodes().contains(id));
    let edge = EdgeId::new();
    s.submit_payload(Cmd::AddEdge {
        id: edge,
        kind: crate::node_registry::IMAGE_ID,
        source: a,
        target: b,
    });
    assert!(layout(&s).1.paths.contains_key(&edge));
    assert!(drag(
        &mut s,
        &Endpoint::new(a, "out"),
        &Endpoint::new(b, "in")
    ));
    assert_eq!(s.engine.edges().len(), 2);
}

#[test]
fn node_drag_moves_wire_anchor_and_hidden_nodes_hide_wires() {
    let (mut s, [a, b, _]) = setup();
    let out = Endpoint::new(a, "out");
    assert!(drag(&mut s, &out, &Endpoint::new(b, "in")));
    let id = only(&s);
    let (_, before) = layout(&s);
    let mut t = s.engine.nodes().get(a).unwrap().transform;
    t.position = P::from_f64(60., 30.);
    s.preview_transforms.insert(a, t);
    let (_, preview) = layout(&s);
    assert_eq!(preview.paths[&id][0], preview.ports[&out]);
    assert_ne!(preview.ports[&out], before.ports[&out]);
    s.cancel_drag();
    s.submit_payload(Cmd::SetNodeFlag {
        id: a,
        flag: pg_model::NodeFlags::HIDDEN.bits(),
        enabled: true,
    });
    let (_, hidden) = layout(&s);
    assert!(!hidden.ports.contains_key(&out));
    assert!(hidden.paths.is_empty());
}

#[test]
fn vertical_and_mixed_connections_preview_reconnect_and_persist() {
    use pg_model::PortSide;
    let (mut s, [a, b, c]) = setup();
    let bottom = Endpoint::new(a, "out_bottom");
    let top = Endpoint::new(c, "in_top");
    let (doc, w) = layout(&s);
    for (pin, side) in [(&bottom, PortSide::Bottom), (&top, PortSide::Top)] {
        let r = doc.spatial().bounds_of(pin.node).unwrap().rect;
        assert!(w.ports[pin].x > r.min().x && w.ports[pin].x < r.max().x);
        assert_eq!(
            w.ports[pin].y,
            if side == PortSide::Bottom {
                r.max().y
            } else {
                r.min().y
            }
        );
    }
    assert!(s.wire_press(&doc, &w, w.ports[&top], false, false));
    s.wiring.update(&doc, &w, w.ports[&bottom]);
    let preview = s.wiring.preview(&w);
    assert!(preview.valid);
    let commands = s.wiring.release(&doc, &w, w.ports[&bottom]);
    s.submit_wires(commands);
    let id = only(&s);
    let (_, after) = layout(&s);
    assert_eq!(after.paths[&id], preview.points);
    let path = &after.paths[&id];
    assert!(path[1].y > path[0].y && path[path.len() - 2].y < path.last().unwrap().y);
    let left = Endpoint::new(b, "in");
    assert!(drag(&mut s, &top, &left));
    assert_eq!(wire(&s, id).target, left);
    let mut ports = s.engine.nodes().get(a).unwrap().ports().to_vec();
    ports.iter_mut().find(|p| p.id == bottom.port).unwrap().side = PortSide::Left;
    s.submit_payload(Cmd::set_ports(a, ports));
    let (doc, w) = layout(&s);
    assert_eq!(
        w.ports[&bottom].x,
        doc.spatial().bounds_of(a).unwrap().rect.min().x
    );
    assert_ne!(w.ports[&bottom], w.ports[&Endpoint::new(a, "in")]);
    assert_eq!(wire(&s, id).source, bottom);
    assert!(s.undo());
    assert_eq!(s.engine.port(&bottom).unwrap().side, PortSide::Bottom);
    assert!(s.redo());
    s.selection.set(vec![a, b]);
    let payload = s.copy_selection().unwrap();
    let json = payload.to_system_json().unwrap();
    s.paste_payload(&pg_model::ClipboardPayload::parse_system_json(&json).unwrap())
        .unwrap();
    s.save();
    s.open_project(s.project_id.unwrap()).unwrap();
    assert_eq!(s.engine.edges().len(), 2);
    for (_, edge) in s.engine.edges().iter() {
        let conn = edge.connection().unwrap();
        assert_eq!(s.engine.port(&conn.source).unwrap().side, PortSide::Left);
        assert_eq!(conn.source.port, "out_bottom");
        assert_eq!(conn.target.port, "in");
    }
}

#[test]
fn orthogonal_routes_leave_and_enter_the_correct_sides() {
    use pg_model::PortSide as Side;
    let (mut s, [a, _, c]) = setup();
    assert!(drag(
        &mut s,
        &Endpoint::new(a, "out"),
        &Endpoint::new(c, "in")
    ));
    let id = only(&s);
    s.submit_payload(Cmd::SetAttribute {
        target: AttributeTarget::Edge(id),
        key: STYLE.into(),
        value: AttrValue::Str("orthogonal".into()),
    });
    let outward = |side, from: P, to: P| match side {
        Side::Left => to.x < from.x,
        Side::Right => to.x > from.x,
        Side::Top => to.y < from.y,
        Side::Bottom => to.y > from.y,
    };
    for source in Side::ALL {
        for target in Side::ALL {
            s.submit_payload(Cmd::set_ports(
                a,
                vec![Port::new("out", Dir::Output, "*").on(source)],
            ));
            s.submit_payload(Cmd::set_ports(
                c,
                vec![Port::new("in", Dir::Input, "*").on(target)],
            ));
            let (_, w) = layout(&s);
            let path = &w.paths[&id];
            assert!(
                path.windows(2)
                    .all(|p| p[0].x == p[1].x || p[0].y == p[1].y)
            );
            assert!(outward(source, path[0], path[1]));
            assert!(outward(target, path[path.len() - 1], path[path.len() - 2]));
        }
    }
}

#[test]
fn slice_recomputes_the_final_line_and_undoes_nodes_and_edges_together() {
    let (mut s, [a, b, c]) = setup();
    assert!(drag(
        &mut s,
        &Endpoint::new(a, "out"),
        &Endpoint::new(b, "in")
    ));
    let edge = only(&s);
    let (doc, w) = layout(&s);
    let start = P::from_f64(170., -40.);
    let end = P::from_f64(170., 190.);
    assert!(!s.begin_slice(&doc, &w, P::from_f64(10., 10.)));
    assert!(!s.begin_slice(
        &doc,
        &w,
        P::new(
            pg_model::Fixed::from_f64(170.),
            w.ports[&Endpoint::new(a, "out")].y
        )
    ));
    s.selection.add(a);
    s.selection.add(c);
    assert!(s.begin_slice(&doc, &w, start));
    s.wiring.update(&doc, &w, end);
    let preview = s.wiring.preview(&w);
    assert_eq!(preview.points, [start, end]);
    assert_eq!(preview.cut_nodes, [c].into());
    assert_eq!(preview.cut, [edge].into());
    assert!(s.engine.nodes().contains(c));
    assert_eq!(only(&s), edge);
    s.wiring.update(&doc, &w, P::from_f64(400., -20.));
    let preview = s.wiring.preview(&w);
    assert!(preview.cut_nodes.is_empty() && preview.cut.is_empty());
    s.finish_slice(&doc, &w, end);
    assert!(!s.wiring.active());
    assert_eq!(s.selection.to_vec(), [a]);
    assert!(!s.engine.nodes().contains(c));
    assert!(s.engine.edges().is_empty());
    assert!(s.undo());
    assert!(s.engine.nodes().contains(c));
    assert_eq!(only(&s), edge);
    assert!(s.redo());
    assert!(!s.engine.nodes().contains(c));
    assert!(s.engine.edges().is_empty());
}

#[test]
fn slice_cancellation_jitter_and_protected_nodes_do_not_delete() {
    let (mut s, [a, b, c]) = setup();
    for (id, flag) in [
        (a, pg_model::NodeFlags::LOCKED),
        (b, pg_model::NodeFlags::HIDDEN),
    ] {
        s.submit_payload(Cmd::SetNodeFlags {
            id,
            flags: flag.bits(),
            enabled: true,
        });
    }
    let (doc, w) = layout(&s);
    let before = s.engine.document().clone();
    assert!(s.begin_slice(&doc, &w, P::from_f64(-20., 10.)));
    s.finish_slice(&doc, &w, P::from_f64(400., 10.));
    assert!(!s.begin_slice(&doc, &w, w.ports[&Endpoint::new(c, "in_top")]));
    assert!(s.begin_slice(&doc, &w, P::from_f64(270., 99.)));
    s.finish_slice(&doc, &w, P::from_f64(270., 101.));
    let end = P::from_f64(170., 110.);
    assert!(s.begin_slice(&doc, &w, P::from_f64(170., 60.)));
    s.wiring.update(&doc, &w, end);
    assert!(s.wiring.preview(&w).cut_nodes.contains(&c));
    s.cancel_drag();
    s.finish_slice(&doc, &w, end);
    assert_eq!(s.engine.document(), &before);
}

#[test]
fn slice_previews_cascade_and_removes_incident_edge_only_once() {
    let (mut s, [a, b, _]) = setup();
    assert!(drag(
        &mut s,
        &Endpoint::new(a, "out"),
        &Endpoint::new(b, "in")
    ));
    let edge = only(&s);
    let (doc, w) = layout(&s);
    let end = P::from_f64(20., 65.);
    assert!(s.begin_slice(&doc, &w, P::from_f64(20., -15.)));
    s.wiring.update(&doc, &w, end);
    assert!(s.wiring.preview(&w).cut.contains(&edge));
    s.finish_slice(&doc, &w, end);
    assert!(!s.engine.nodes().contains(a));
    assert!(s.engine.nodes().contains(b));
    assert!(s.engine.edges().is_empty());
    assert!(s.undo());
    assert_eq!(only(&s), edge);
    assert!(s.engine.nodes().contains(a));
}

#[test]
fn each_side_accepts_both_flow_directions_and_survives_history() {
    use pg_model::PortSide;
    let (mut s, [a, b, _]) = setup();
    for side in PortSide::ALL {
        let port_id = |id, direction| {
            s.engine
                .nodes()
                .get(id)
                .unwrap()
                .ports()
                .iter()
                .find(|p| p.side == side && p.direction == direction)
                .map(|p| p.id.clone())
        };
        let endpoint = |id, direction| Endpoint::new(id, port_id(id, direction).unwrap());
        let src = endpoint(a, Dir::Output);
        let dst = endpoint(b, Dir::Input);
        let (_, wires) = layout(&s);
        if let Some(other) = port_id(a, Dir::Input) {
            assert_ne!(wires.ports[&src], wires.ports[&Endpoint::new(a, other)]);
        }
        assert!(drag(&mut s, &src, &dst));
        let edge = only(&s);
        assert_eq!(
            wire(&s, edge),
            Connection {
                source: src,
                target: dst
            }
        );
        assert!(s.undo());
        assert!(s.engine.edges().is_empty());
        assert!(s.redo());
        assert_eq!(only(&s), edge);
        assert!(s.undo());
    }
}
